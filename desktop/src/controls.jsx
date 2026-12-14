import { useEffect, useState } from "react";
import Dropdown from "./Dropdown";
import { comboLabel, keyFromEvent, keyName, keyNames, keyValue } from "./keys";

export function Slider({ label, value, min, max, step, format, onChange, hint }) {
  return (
    <label className="slider">
      <span className="slider-head">
        <span>{label}</span>
        <output>{format ? format(value) : value}</output>
      </span>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onChange(Number(e.target.value))}
      />
      {hint && <small>{hint}</small>}
    </label>
  );
}

export function Toggle({ label, checked, onChange, hint, disabled }) {
  return (
    <label className={"toggle" + (disabled ? " disabled" : "")}>
      <input
        type="checkbox"
        role="switch"
        checked={!!checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span className="switch" aria-hidden="true" />
      <span>
        {label}
        {hint && <small>{hint}</small>}
      </span>
    </label>
  );
}

/** Click, then press a key combination. Escape alone cancels. */
export function ComboRecorder({ value = [], onChange, label = "Shortcut" }) {
  const [recording, setRecording] = useState(false);
  const [keys, setKeys] = useState([]);
  useEffect(() => {
    if (!recording) return;
    const pressed = new Set();
    let combo = [];
    function down(event) {
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      const key = keyFromEvent(event);
      if (!key) return;
      if (key === "Escape" && !combo.length) {
        setRecording(false);
        return;
      }
      pressed.add(key);
      if (!combo.includes(key)) combo = [...combo, key];
      setKeys(combo);
    }
    function up(event) {
      event.preventDefault();
      const key = keyFromEvent(event);
      pressed.delete(key);
      if (!pressed.size && combo.length) {
        onChange(combo);
        setRecording(false);
      }
    }
    window.addEventListener("keydown", down, true);
    window.addEventListener("keyup", up, true);
    return () => {
      window.removeEventListener("keydown", down, true);
      window.removeEventListener("keyup", up, true);
    };
  }, [recording]);
  return (
    <button
      className={"combo" + (recording ? " recording" : "")}
      aria-label={label}
      onClick={() => {
        setKeys([]);
        setRecording(true);
      }}
    >
      {recording
        ? keys.length
          ? comboLabel(keys)
          : "Press keys…"
        : value.length
          ? comboLabel(value)
          : "Record shortcut"}
    </button>
  );
}

export function KeySelect({ value, onChange, label, disabled }) {
  const name = keyName(value);
  return (
    <Dropdown
      aria-label={label}
      disabled={disabled}
      value={name}
      onChange={(e) => onChange(keyValue(e.target.value))}
    >
      {keyNames.map((key) => (
        <option key={key} value={key}>
          {key}
        </option>
      ))}
    </Dropdown>
  );
}

export function Modal({ title, subtitle, onClose, children, footer, wide }) {
  useEffect(() => {
    const close = (event) => event.key === "Escape" && onClose();
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [onClose]);
  return (
    <div className="modal-backdrop" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={"modal" + (wide ? " wide" : "")} role="dialog" aria-modal="true" aria-label={title}>
        <header className="modal-header">
          <div>
            <h2>{title}</h2>
            {subtitle && <p>{subtitle}</p>}
          </div>
          <button className="ghost" aria-label="Close" onClick={onClose}>
            ×
          </button>
        </header>
        <div className="modal-body">{children}</div>
        {footer && <footer className="modal-footer">{footer}</footer>}
      </div>
    </div>
  );
}

export function Tabs({ tabs, value, onChange }) {
  return (
    <div className="tabs" role="tablist">
      {tabs.map((tab) => (
        <button
          key={tab}
          role="tab"
          aria-selected={value === tab}
          className={value === tab ? "selected" : ""}
          onClick={() => onChange(tab)}
        >
          {tab}
        </button>
      ))}
    </div>
  );
}
