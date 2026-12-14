// Key names match the engine's rdev::Key serialization.
export const mediaCodes = {
  VolumeUp: 65536,
  VolumeDown: 65537,
  BrightnessUp: 65538,
  BrightnessDown: 65539,
  Mute: 65543,
  PlayPause: 65552,
  NextTrack: 65553,
  PreviousTrack: 65554,
};

export const keyValue = (name) =>
  mediaCodes[name] === undefined ? name : { Unknown: mediaCodes[name] };

export const keyLabel = (key) => {
  if (typeof key === "string") return pretty[key] || key.replace(/^Key/, "");
  return (
    Object.keys(mediaCodes).find((name) => mediaCodes[name] === key.Unknown) ||
    `Key ${key.Unknown}`
  );
};

const pretty = {
  ControlLeft: "Ctrl",
  ControlRight: "Right Ctrl",
  ShiftLeft: "Shift",
  ShiftRight: "Right Shift",
  Alt: "Alt",
  AltGr: "Right Alt",
  MetaLeft: "Super / ⌘",
  MetaRight: "Right Super / ⌘",
  UpArrow: "↑",
  DownArrow: "↓",
  LeftArrow: "←",
  RightArrow: "→",
  Return: "Enter",
  ScrollLock: "Scroll Lock",
  Escape: "Esc",
};

export const keyNames = [
  ...Array.from({ length: 26 }, (_, i) => "Key" + String.fromCharCode(65 + i)),
  ...Array.from({ length: 10 }, (_, i) => "Num" + i),
  ...Array.from({ length: 12 }, (_, i) => "F" + (i + 1)),
  "Alt",
  "AltGr",
  "ControlLeft",
  "ControlRight",
  "MetaLeft",
  "MetaRight",
  "ShiftLeft",
  "ShiftRight",
  "CapsLock",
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
  "PageUp",
  "PageDown",
  "Insert",
  "Delete",
  "PrintScreen",
  "ScrollLock",
  "Pause",
  ...Object.keys(mediaCodes),
];

// Browser KeyboardEvent.code → engine key name.
const codeMap = {
  AltLeft: "Alt",
  AltRight: "AltGr",
  ControlLeft: "ControlLeft",
  ControlRight: "ControlRight",
  ShiftLeft: "ShiftLeft",
  ShiftRight: "ShiftRight",
  MetaLeft: "MetaLeft",
  MetaRight: "MetaRight",
  OSLeft: "MetaLeft",
  OSRight: "MetaRight",
  ArrowUp: "UpArrow",
  ArrowDown: "DownArrow",
  ArrowLeft: "LeftArrow",
  ArrowRight: "RightArrow",
  Enter: "Return",
  NumpadEnter: "KpReturn",
  Escape: "Escape",
  Tab: "Tab",
  Backspace: "Backspace",
  Space: "Space",
  CapsLock: "CapsLock",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  Insert: "Insert",
  Delete: "Delete",
  PrintScreen: "PrintScreen",
  ScrollLock: "ScrollLock",
  Pause: "Pause",
  Minus: "Minus",
  Equal: "Equal",
  BracketLeft: "LeftBracket",
  BracketRight: "RightBracket",
  Semicolon: "SemiColon",
  Quote: "Quote",
  Backquote: "BackQuote",
  Backslash: "BackSlash",
  Comma: "Comma",
  Period: "Dot",
  Slash: "Slash",
};

export function keyFromEvent(event) {
  const code = event.code;
  if (codeMap[code]) return codeMap[code];
  if (/^Key[A-Z]$/.test(code)) return code;
  if (/^Digit\d$/.test(code)) return "Num" + code.slice(5);
  if (/^F\d{1,2}$/.test(code)) return code;
  if (/^Numpad\d$/.test(code)) return "Kp" + code.slice(6);
  return null;
}

export const comboLabel = (keys) => keys.map(keyLabel).join(" + ") || "—";

export const sameKey = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/** Engine key value → dropdown name. */
export const keyName = (key) =>
  typeof key === "string"
    ? key
    : Object.keys(mediaCodes).find((name) => mediaCodes[name] === key.Unknown) || String(key.Unknown);
