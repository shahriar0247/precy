import React, { useEffect, useState } from "react";
import Dropdown from "./Dropdown";
import { ComboRecorder, Slider, Toggle } from "./controls";
import { comboLabel } from "./keys";

const directions = ["left", "right", "up", "down"];
const arrows = { left: "←", right: "→", up: "↑", down: "↓" };

const sendPresets = {
  "Mac · Mission Control": ["ControlLeft", "UpArrow"],
  "Mac · App windows": ["ControlLeft", "DownArrow"],
  "Mac · Next space": ["ControlLeft", "RightArrow"],
  "Mac · Previous space": ["ControlLeft", "LeftArrow"],
  "Windows · Task view": ["MetaLeft", "Tab"],
  "Windows · Next desktop": ["MetaLeft", "ControlLeft", "RightArrow"],
  "Windows · Previous desktop": ["MetaLeft", "ControlLeft", "LeftArrow"],
  "Linux · Next workspace": ["ControlLeft", "Alt", "RightArrow"],
  "Linux · Previous workspace": ["ControlLeft", "Alt", "LeftArrow"],
  "Browser back": ["Alt", "LeftArrow"],
  "Browser forward": ["Alt", "RightArrow"],
};

/** Serialize an action to a dropdown value and back. */
function actionKey(action) {
  if (!action) return "none";
  if (action.type === "switch_to") return "switch_to:" + action.screen;
  if (action.type === "send_keys") {
    const preset = Object.entries(sendPresets).find(
      ([, keys]) => JSON.stringify(keys) === JSON.stringify(action.keys),
    );
    return preset ? "preset:" + preset[0] : "send_keys";
  }
  return action.type;
}
function actionFrom(value, previous) {
  if (value === "none") return null;
  if (value.startsWith("switch_to:")) return { type: "switch_to", screen: value.slice(10) };
  if (value.startsWith("preset:")) return { type: "send_keys", keys: sendPresets[value.slice(7)] };
  if (value === "send_keys")
    return { type: "send_keys", keys: previous?.type === "send_keys" ? previous.keys : [] };
  return { type: value };
}

function ActionSelect({ action, screens, onChange, label, allowNone }) {
  const options = [
    allowNone && ["none", "Do nothing"],
    ["home", "Return pointer to this computer"],
    ["next", "Cycle to next computer"],
    ["lock", "Lock / unlock pointer to current computer"],
    ...screens.map((s) => ["switch_to:" + s.name, "Move pointer to " + (s.options?.label || s.name.replace(/\.$/, ""))]),
    ...Object.keys(sendPresets).map((name) => ["preset:" + name, "Send " + name]),
    ["send_keys", "Send custom keys…"],
  ].filter(Boolean);
  return (
    <div className="action-select">
      <Dropdown aria-label={label} value={actionKey(action)} onChange={(e) => onChange(actionFrom(e.target.value, action))}>
        {options.map(([value, text]) => (
          <option key={value} value={value}>
            {text}
          </option>
        ))}
      </Dropdown>
      {action?.type === "send_keys" && actionKey(action) === "send_keys" && (
        <ComboRecorder label="Keys to send" value={action.keys} onChange={(keys) => onChange({ type: "send_keys", keys })} />
      )}
    </div>
  );
}

export default function InputPage({ state, act, busy }) {
  const [draft, setDraft] = useState(state.switching);
  const [dirty, setDirty] = useState(false);
  useEffect(() => {
    if (!dirty) setDraft(state.switching);
  }, [state.switching, dirty]);
  if (!draft) return null;
  const set = (patch) => {
    setDraft((d) => ({ ...d, ...patch }));
    setDirty(true);
  };
  const screens = state.screens || [];
  const gesture = (fingers, direction) =>
    draft.gestures.find((g) => g.fingers === fingers && g.direction === direction)?.action || null;
  const setGesture = (fingers, direction, action) =>
    set({
      gestures: [
        ...draft.gestures.filter((g) => !(g.fingers === fingers && g.direction === direction)),
        ...(action ? [{ fingers, direction, action }] : []),
      ],
    });
  async function save() {
    await act("set_switching", draft);
    setDirty(false);
  }
  return (
    <>
      <div className="section-heading sticky-actions">
        <p>
          Controls how the pointer moves between computers. Changes apply immediately to a running
          host.
        </p>
        <div className="button-row">
          <button disabled={!dirty} onClick={() => { setDraft(state.switching); setDirty(false); }}>
            Discard
          </button>
          <button className="primary" disabled={busy || !dirty} onClick={save}>
            Save input settings
          </button>
        </div>
      </div>
      <section className="card">
        <h2>Screen edges</h2>
        <div className="form-grid two">
          <Slider
            label="Switch delay"
            value={draft.delay_ms}
            min={0}
            max={1000}
            step={25}
            format={(v) => (v ? `${v} ms` : "Instant")}
            onChange={(delay_ms) => set({ delay_ms })}
            hint="Hold against an edge this long before the pointer crosses."
          />
          <Slider
            label="Dead corners"
            value={draft.dead_corner}
            min={0}
            max={200}
            step={5}
            format={(v) => (v ? `${v} px` : "Off")}
            onChange={(dead_corner) => set({ dead_corner })}
            hint="Hot corners and window controls near corners never switch screens."
          />
          <div>
            <Toggle
              label="Double-tap the edge to switch"
              checked={draft.double_tap_ms > 0}
              onChange={(on) => set({ double_tap_ms: on ? 350 : 0 })}
              hint="Prevents accidental switching while working near an edge."
            />
            {draft.double_tap_ms > 0 && (
              <Slider
                label="Double-tap window"
                value={draft.double_tap_ms}
                min={150}
                max={1000}
                step={25}
                format={(v) => `${v} ms`}
                onChange={(double_tap_ms) => set({ double_tap_ms })}
              />
            )}
          </div>
          <Slider
            label="Edge gap tolerance"
            value={draft.edge_gap}
            min={0}
            max={200}
            step={2}
            format={(v) => `${v} px`}
            onChange={(edge_gap) => set({ edge_gap })}
            hint="Screens this close in the layout still count as touching."
          />
          <Toggle
            label="Press Esc five times to return control"
            checked={draft.escape_return}
            onChange={(escape_return) => set({ escape_return })}
            hint="Emergency return when a client stops responding."
          />
        </div>
      </section>
      <section className="card">
        <div className="section-heading">
          <div>
            <h2>Hotkeys</h2>
            <p>Run on this host computer, even while the pointer is on another computer.</p>
          </div>
          <button onClick={() => set({ hotkeys: [...draft.hotkeys, { keys: [], action: { type: "next" } }] })}>
            Add hotkey
          </button>
        </div>
        {!draft.hotkeys.length && <p className="muted">No hotkeys yet.</p>}
        {draft.hotkeys.map((hotkey, index) => (
          <div className="rule-row" key={index}>
            <ComboRecorder
              value={hotkey.keys}
              onChange={(keys) => set({ hotkeys: draft.hotkeys.map((h, i) => (i === index ? { ...h, keys } : h)) })}
            />
            <span>→</span>
            <ActionSelect
              label="Hotkey action"
              action={hotkey.action}
              screens={screens}
              onChange={(action) =>
                action && set({ hotkeys: draft.hotkeys.map((h, i) => (i === index ? { ...h, action } : h)) })
              }
            />
            <button className="ghost" aria-label="Remove hotkey" onClick={() => set({ hotkeys: draft.hotkeys.filter((_, i) => i !== index) })}>
              ×
            </button>
          </div>
        ))}
        {draft.hotkeys.some((h) => !h.keys.length) && (
          <p className="warning">Record a key combination for every hotkey before saving.</p>
        )}
      </section>
      <section className="card">
        <h2>Touchpad gestures</h2>
        <p>
          Three- and four-finger swipes on this host's touchpad. One-finger movement, tapping and
          two-finger scrolling are forwarded automatically and follow each computer's scroll
          settings. Gesture detection currently needs a Linux X11 host.
        </p>
        <div className="gesture-grid">
          <span />
          {directions.map((d) => (
            <strong key={d}>
              {arrows[d]} {d}
            </strong>
          ))}
          {[3, 4].map((fingers) => (
            <React.Fragment key={fingers}>
              <strong>{fingers} fingers</strong>
              {directions.map((direction) => (
                <ActionSelect
                  key={direction}
                  allowNone
                  label={`${fingers}-finger swipe ${direction}`}
                  action={gesture(fingers, direction)}
                  screens={screens}
                  onChange={(action) => setGesture(fingers, direction, action)}
                />
              ))}
            </React.Fragment>
          ))}
        </div>
        <div className="button-row">
          <button
            onClick={() =>
              set({
                gestures: [
                  { fingers: 3, direction: "up", action: { type: "send_keys", keys: sendPresets["Mac · Mission Control"] } },
                  { fingers: 3, direction: "down", action: { type: "send_keys", keys: sendPresets["Mac · App windows"] } },
                  { fingers: 3, direction: "left", action: { type: "send_keys", keys: sendPresets["Mac · Next space"] } },
                  { fingers: 3, direction: "right", action: { type: "send_keys", keys: sendPresets["Mac · Previous space"] } },
                  { fingers: 4, direction: "left", action: { type: "next" } },
                  { fingers: 4, direction: "right", action: { type: "home" } },
                ],
              })
            }
          >
            Use macOS-style gestures
          </button>
          <button onClick={() => set({ gestures: [] })}>Clear gestures</button>
        </div>
        {draft.gestures.some((g) => g.action.type === "send_keys") && (
          <p className="muted">
            Gestures that send keys go to the computer that currently has the pointer:{" "}
            {draft.gestures
              .filter((g) => g.action.type === "send_keys")
              .map((g) => `${g.fingers}${arrows[g.direction]} ${comboLabel(g.action.keys)}`)
              .join(" · ")}
          </p>
        )}
      </section>
    </>
  );
}
