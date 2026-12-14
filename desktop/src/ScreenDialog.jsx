import { useState } from "react";
import { KeySelect, Modal, Slider, Tabs, Toggle } from "./controls";
import { keyLabel } from "./keys";

export const defaultOptions = {
  enabled: true,
  label: "",
  speed: 1,
  acceleration: true,
  scroll_speed: 1,
  invert_scroll: false,
  invert_hscroll: false,
  key_map: [],
};

const keyPresets = {
  "Mac: Ctrl ↔ ⌘ (copy/paste like Linux/Windows)": [
    { from: "ControlLeft", to: "MetaLeft" },
    { from: "MetaLeft", to: "ControlLeft" },
  ],
  "Mac: Alt ↔ ⌘": [
    { from: "Alt", to: "MetaLeft" },
    { from: "MetaLeft", to: "Alt" },
  ],
  "Caps Lock → Ctrl": [{ from: "CapsLock", to: "ControlLeft" }],
};

/** Suggested layout sizes for a discovered computer. */
export function sizeSuggestions(peer, local) {
  if (!peer) return [];
  const out = [
    { label: "Native resolution (1 : 1)", w: peer.width, h: peer.height },
  ];
  const hostScale = local?.scale || 1;
  const peerScale = peer.scale || 1;
  if (peerScale !== 1 || hostScale !== 1) {
    out.push({
      label: `Match DPI scaling (${Math.round(peerScale * 100)}% → ${Math.round(hostScale * 100)}%)`,
      w: Math.round((peer.width / peerScale) * hostScale),
      h: Math.round((peer.height / peerScale) * hostScale),
    });
  }
  if (peer.mm && local?.mm) {
    const pxPerMm = local.w / local.mm[0];
    out.push({
      label: `Match physical size (${Math.round(peer.mm[0])} × ${Math.round(peer.mm[1])} mm)`,
      w: Math.round(peer.mm[0] * pxPerMm),
      h: Math.round(peer.mm[1] * pxPerMm),
      recommended: true,
    });
  }
  return out;
}

export default function ScreenDialog({ screen, peer, local, connection, onSave, onRemove, onClose }) {
  const [tab, setTab] = useState("Pointer");
  const [draft, setDraft] = useState({
    ...screen,
    options: { ...defaultOptions, ...(screen.options || {}) },
  });
  const [lockAspect, setLockAspect] = useState(true);
  const o = draft.options;
  const set = (patch) => setDraft((d) => ({ ...d, options: { ...d.options, ...patch } }));
  const setSize = (field, value) =>
    setDraft((d) => {
      if (!lockAspect) return { ...d, [field]: value };
      const ratio = d.w / d.h;
      return field === "w"
        ? { ...d, w: value, h: Math.round(value / ratio) }
        : { ...d, h: value, w: Math.round(value * ratio) };
    });
  const suggestions = sizeSuggestions(peer, local);
  const name = o.label || screen.name.replace(/\.$/, "");
  const valid = draft.w >= 100 && draft.h >= 100 && draft.w <= 16384 && draft.h <= 16384 && draft.name.trim();
  return (
    <Modal
      wide
      title={name}
      subtitle={[
        connection?.online ? (connection.can_inject ? "Online" : "Online · input permission required") : "Offline",
        connection?.rtt_ms != null && `${connection.rtt_ms.toFixed(1)} ms round trip`,
        peer?.platform,
        peer && `${peer.width} × ${peer.height}`,
      ]
        .filter(Boolean)
        .join(" · ")}
      onClose={onClose}
      footer={
        <>
          <button className="danger" onClick={onRemove}>
            Remove computer
          </button>
          <span className="spacer" />
          <button onClick={onClose}>Cancel</button>
          <button className="primary" disabled={!valid} onClick={() => onSave(draft)}>
            Save
          </button>
        </>
      }
    >
      <Tabs tabs={["Pointer", "Scrolling", "Size", "Keyboard", "General"]} value={tab} onChange={setTab} />
      {tab === "Pointer" && (
        <div className="form-grid">
          <Slider
            label="Pointer speed"
            value={o.speed}
            min={0.1}
            max={4}
            step={0.05}
            format={(v) => `${v.toFixed(2)}×`}
            onChange={(speed) => set({ speed })}
            hint="Multiplies pointer movement on this computer."
          />
          <Toggle
            label="Pointer acceleration"
            checked={o.acceleration}
            onChange={(acceleration) => set({ acceleration })}
            hint="Faster hand movement travels further. Applies to raw mouse input from Linux X11 hosts; other hosts already accelerate."
          />
          <div className="button-row">
            <button onClick={() => set({ speed: 1, acceleration: true })}>Reset pointer</button>
          </div>
        </div>
      )}
      {tab === "Scrolling" && (
        <div className="form-grid">
          <Slider
            label="Scroll speed"
            value={o.scroll_speed}
            min={0.25}
            max={5}
            step={0.25}
            format={(v) => `${v.toFixed(2)}×`}
            onChange={(scroll_speed) => set({ scroll_speed })}
            hint="Lines per wheel notch or touchpad scroll step. Fractions accumulate."
          />
          <Toggle
            label="Natural scrolling (invert vertical)"
            checked={o.invert_scroll}
            onChange={(invert_scroll) => set({ invert_scroll })}
          />
          <Toggle
            label="Invert horizontal scrolling"
            checked={o.invert_hscroll}
            onChange={(invert_hscroll) => set({ invert_hscroll })}
          />
        </div>
      )}
      {tab === "Size" && (
        <div className="form-grid">
          <p className="muted">
            Size is how far your pointer travels across this computer, measured in this
            computer's pixels — not its resolution. Match the physical size so the pointer
            moves at the same real-world speed on both screens.
          </p>
          {suggestions.length > 0 && (
            <div className="suggestions">
              {suggestions.map((s) => (
                <button
                  key={s.label}
                  className={s.recommended ? "primary-outline" : ""}
                  onClick={() => setDraft((d) => ({ ...d, w: s.w, h: s.h }))}
                >
                  {s.label}
                  <small>
                    {s.w} × {s.h}
                  </small>
                </button>
              ))}
            </div>
          )}
          {!peer && <p className="muted">Start Precy as a client on that computer to detect its size automatically.</p>}
          <div className="field-row">
            <label>
              Width
              <input type="number" min={100} value={Math.round(draft.w)} onChange={(e) => setSize("w", Number(e.target.value))} />
            </label>
            <label>
              Height
              <input type="number" min={100} value={Math.round(draft.h)} onChange={(e) => setSize("h", Number(e.target.value))} />
            </label>
            <Toggle label="Keep aspect ratio" checked={lockAspect} onChange={setLockAspect} />
          </div>
          <div className="button-row">
            <span className="muted">Scale</span>
            {[50, 75, 90, 110, 125, 150, 200].map((percent) => (
              <button
                key={percent}
                onClick={() =>
                  setDraft((d) => ({
                    ...d,
                    w: Math.max(100, Math.round((d.w * percent) / 100)),
                    h: Math.max(100, Math.round((d.h * percent) / 100)),
                  }))
                }
              >
                {percent}%
              </button>
            ))}
          </div>
          <div className="field-row">
            <label>
              X
              <input type="number" value={Math.round(draft.x)} onChange={(e) => setDraft((d) => ({ ...d, x: Number(e.target.value) }))} />
            </label>
            <label>
              Y
              <input type="number" value={Math.round(draft.y)} onChange={(e) => setDraft((d) => ({ ...d, y: Number(e.target.value) }))} />
            </label>
          </div>
        </div>
      )}
      {tab === "Keyboard" && (
        <div className="form-grid">
          <p className="muted">
            Remap keys before they reach this computer, like Input Leap's modifier options.
            The receiving computer's own incoming shortcut profile still applies afterwards.
          </p>
          <div className="suggestions">
            {Object.entries(keyPresets).map(([label, rules]) => (
              <button
                key={label}
                onClick={() =>
                  set({
                    key_map: [
                      ...o.key_map.filter((r) => !rules.some((n) => keyLabel(n.from) === keyLabel(r.from))),
                      ...rules,
                    ],
                  })
                }
              >
                {label}
              </button>
            ))}
          </div>
          {o.key_map.map((rule, index) => (
            <div className="rule-row" key={index}>
              <KeySelect
                label="Remap from"
                value={rule.from}
                onChange={(from) => set({ key_map: o.key_map.map((r, i) => (i === index ? { ...r, from } : r)) })}
              />
              <span>→</span>
              <KeySelect
                label="Remap to"
                value={rule.to}
                onChange={(to) => set({ key_map: o.key_map.map((r, i) => (i === index ? { ...r, to } : r)) })}
              />
              <button className="ghost" aria-label="Remove remap" onClick={() => set({ key_map: o.key_map.filter((_, i) => i !== index) })}>
                ×
              </button>
            </div>
          ))}
          <div className="button-row">
            <button onClick={() => set({ key_map: [...o.key_map, { from: "Alt", to: "MetaLeft" }] })}>Add remap</button>
            {o.key_map.length > 0 && <button onClick={() => set({ key_map: [] })}>Clear all</button>}
          </div>
        </div>
      )}
      {tab === "General" && (
        <div className="form-grid">
          <Toggle
            label="Allow switching to this computer"
            checked={o.enabled}
            onChange={(enabled) => set({ enabled })}
            hint="Disabled computers stay in the layout but the pointer never crosses into them."
          />
          <label>
            Display name
            <input value={o.label} placeholder={screen.name.replace(/\.$/, "")} maxLength={64} onChange={(e) => set({ label: e.target.value })} />
          </label>
          <div className="field-row">
            <label className="grow">
              Address
              <input value={draft.name} onChange={(e) => setDraft((d) => ({ ...d, name: e.target.value }))} />
            </label>
            <label>
              UDP port
              <input type="number" value={draft.port} onChange={(e) => setDraft((d) => ({ ...d, port: Number(e.target.value) }))} />
            </label>
          </div>
        </div>
      )}
    </Modal>
  );
}
