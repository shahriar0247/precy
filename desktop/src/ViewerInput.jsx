import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
const control = (command, arguments_ = {}) =>
  invoke("control", { command, arguments: arguments_ });
const aliases = {
  AltLeft: "Alt",
  AltRight: "AltGr",
  Enter: "Return",
  ArrowUp: "UpArrow",
  ArrowDown: "DownArrow",
  ArrowLeft: "LeftArrow",
  ArrowRight: "RightArrow",
  BracketLeft: "LeftBracket",
  BracketRight: "RightBracket",
  Semicolon: "SemiColon",
  Backslash: "BackSlash",
  Backquote: "BackQuote",
  Period: "Dot",
  NumpadEnter: "KpReturn",
  NumpadSubtract: "KpMinus",
  NumpadAdd: "KpPlus",
  NumpadMultiply: "KpMultiply",
  NumpadDivide: "KpDivide",
  NumpadDecimal: "KpDelete",
};
const keys = new Set(
  "Backspace CapsLock ControlLeft ControlRight Delete End Escape Home MetaLeft MetaRight PageDown PageUp ShiftLeft ShiftRight Space Tab PrintScreen ScrollLock Pause NumLock Minus Equal Quote Comma Slash Insert".split(
    " ",
  ),
);
function keyFor(code) {
  if (aliases[code]) return aliases[code];
  if (
    /^Key[A-Z]$/.test(code) ||
    /^F([1-9]|1[0-2])$/.test(code) ||
    keys.has(code)
  )
    return code;
  if (/^Digit[0-9]$/.test(code)) return "Num" + code.slice(-1);
  if (/^Numpad[0-9]$/.test(code)) return "Kp" + code.slice(-1);
  return null;
}
export default function ViewerInput({ canvas, host, region, report }) {
  const [enabled, setEnabled] = useState(false);
  useEffect(() => {
    if (!enabled) return;
    const target = canvas.current;
    if (!target) return;
    let disposed = false,
      chain = Promise.resolve(),
      queued = 0,
      lastMove = 0,
      escape = [],
      wheelX = 0,
      wheelY = 0;
    function stop() {
      if (disposed) return;
      disposed = true;
      setEnabled(false);
      control("viewer_control_stop").catch(() => {});
    }
    function send(args = {}) {
      if (disposed) return;
      if (++queued > 128) {
        report("Viewer input could not keep up; control stopped.");
        stop();
        return;
      }
      chain = chain
        .then(() => (disposed ? undefined : control("viewer_input", args)))
        .catch((error) => {
          report(String(error));
          stop();
        })
        .finally(() => queued--);
    }
    function position(event) {
      const rect = target.getBoundingClientRect();
      return [
        Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width)),
        Math.max(0, Math.min(1, (event.clientY - rect.top) / rect.height)),
      ];
    }
    function move(event) {
      if (performance.now() - lastMove < 8) return;
      lastMove = performance.now();
      send({ position: position(event) });
    }
    function button(event) {
      const button = ["Left", "Middle", "Right"][event.button];
      if (!button) {
        report("This viewer does not support that mouse button.");
        return;
      }
      event.preventDefault();
      if (event.type === "pointerdown")
        target.setPointerCapture(event.pointerId);
      send({
        event: {
          [event.type === "pointerdown" ? "ButtonPress" : "ButtonRelease"]:
            button,
        },
        position: position(event),
      });
    }
    function key(event) {
      const key = keyFor(event.code);
      if (!key) {
        report(
          `The viewer cannot forward ${event.code || "this key"}; use edge sharing for native input capture.`,
        );
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      if (key === "Escape" && event.type === "keydown") {
        const now = performance.now();
        escape = escape.filter((time) => now - time < 1500);
        escape.push(now);
        if (escape.length >= 5) {
          stop();
          return;
        }
      }
      send({
        event: { [event.type === "keydown" ? "KeyPress" : "KeyRelease"]: key },
      });
    }
    function wheel(event) {
      event.preventDefault();
      const scale =
        event.deltaMode === 0 ? 40 : event.deltaMode === 2 ? 0.1 : 1;
      wheelX -= event.deltaX / scale;
      wheelY -= event.deltaY / scale;
      const x = Math.trunc(wheelX),
        y = Math.trunc(wheelY);
      wheelX -= x;
      wheelY -= y;
      if (x || y)
        send({
          event: {
            Wheel: {
              delta_x: Math.max(-120, Math.min(120, x)),
              delta_y: Math.max(-120, Math.min(120, y)),
            },
          },
          position: position(event),
        });
    }
    function context(event) {
      event.preventDefault();
    }
    function visibility() {
      if (document.hidden) stop();
    }
    const handlers = {
      pointermove: move,
      pointerdown: button,
      pointerup: button,
      pointercancel: stop,
      keydown: key,
      keyup: key,
      wheel,
      contextmenu: context,
      blur: stop,
    };
    target.tabIndex = 0;
    target.focus();
    for (const [name, handler] of Object.entries(handlers))
      target.addEventListener(name, handler, { passive: false });
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("blur", stop);
    window.addEventListener("pagehide", stop);
    const heartbeat = setInterval(() => send(), 250);
    return () => {
      stop();
      clearInterval(heartbeat);
      for (const [name, handler] of Object.entries(handlers))
        target.removeEventListener(name, handler);
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("blur", stop);
      window.removeEventListener("pagehide", stop);
    };
  }, [enabled, host, region?.x, region?.y, region?.width, region?.height]);
  return (
    <div className="viewer-input">
      <button
        disabled={!region}
        onClick={async () => {
          if (enabled) {
            setEnabled(false);
            return;
          }
          try {
            await control("viewer_control_start", { host, region });
            setEnabled(true);
          } catch (error) {
            report(String(error));
          }
        }}
      >
        {enabled ? "Release viewer control" : "Control remote computer"}
      </button>
      <p>
        {!region
          ? "This stream has no verified input mapping. Update both apps or use a display the desktop portal can map to input."
          : enabled
            ? "Viewer has input focus. Click outside it or press Escape five times to release control."
            : "Start the remote computer’s Client session before enabling control. OS-reserved shortcuts require native edge sharing."}
      </p>
    </div>
  );
}
