import { useEffect, useState } from "react";

export default function ClipboardSettings({ state, act, busy }) {
  const settings = state.clipboard || {};
  const [peer, setPeer] = useState(settings.peer || "");
  const [files, setFiles] = useState(Boolean(settings.files));
  useEffect(() => {
    setPeer(settings.peer || "");
    setFiles(Boolean(settings.files));
  }, [settings.peer, settings.files]);
  const status = state.clipboard_status;
  return (
    <section className="card clipboard-settings">
      <h2>Clipboard sharing</h2>
      <p>
        Share plain text with one trusted computer using your pairing key.
        Enable sharing on both computers and enter the other computer’s IP
        address on each. Linux Wayland will request desktop clipboard
        permission. Sharing runs while Precy is open, including when input
        sharing is stopped.
      </p>
      <label>
        Clipboard peer address
        <input
          value={peer}
          placeholder="192.168.50.2"
          onChange={(event) => setPeer(event.target.value)}
          disabled={busy || settings.enabled}
        />
      </label>
      <label className="clipboard-file-option">
        <input
          type="checkbox"
          checked={files}
          disabled={busy || settings.enabled}
          onChange={(event) => setFiles(event.target.checked)}
        />
        Also share copied files (up to 16 regular files, 1 GiB total)
      </label>
      <p>
        Copied files download into Downloads/Precy/Clipboard and become
        available to paste after every file passes integrity verification.
        Folders, images, and rich text formatting are not supported. Cut files
        are copied; Precy never removes the originals.
      </p>
      <button
        disabled={busy || (!settings.enabled && !peer.trim())}
        onClick={() =>
          act("clipboard_settings", {
            enabled: !settings.enabled,
            peer: peer.trim(),
            files,
          })
        }
      >
        {settings.enabled
          ? "Disable clipboard sharing"
          : "Enable clipboard sharing"}
      </button>
      {settings.enabled && (
        <button
          disabled={busy || !status}
          onClick={() => act("clipboard_send")}
        >
          Share clipboard now
        </button>
      )}
      <p role="status" aria-live="polite">
        {state.clipboard_error ||
          status?.error ||
          status?.state ||
          "Clipboard sharing is off."}
        {status && ` · ${status.sent} sent · ${status.received} received`}
      </p>
      {settings.enabled && (
        <p>
          Copy new content after enabling. Disable and enable again to retry a
          denied or revoked desktop permission.
        </p>
      )}
    </section>
  );
}
