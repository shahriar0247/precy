"""AppIndicator tray icon for Linux desktops.

Runs under a GI-capable system python3 — the app venv has no PyGObject, so
pystray can only offer XEmbed, which GNOME Wayland trays don't display.
Prints single-word events on stdout: "ready", "open", "quit". Exits when
stdin closes (parent gone) so it can't orphan.
"""
from __future__ import annotations

import sys

import gi
gi.require_version("AppIndicator3", "0.1")
gi.require_version("Gtk", "3.0")
from gi.repository import AppIndicator3, GLib, Gtk  # noqa: E402


def _emit(word):
    print(word, flush=True)


def main() -> int:
    icon = sys.argv[1] if len(sys.argv) > 1 else "input-keyboard"
    indicator = AppIndicator3.Indicator.new(
        "precisionkvm", icon, AppIndicator3.IndicatorCategory.APPLICATION_STATUS)
    indicator.set_status(AppIndicator3.IndicatorStatus.ACTIVE)
    indicator.set_title("PrecisionKVM")

    menu = Gtk.Menu()
    item = Gtk.MenuItem(label="Open PrecisionKVM")
    item.connect("activate", lambda *_: _emit("open"))
    item.show()
    menu.append(item)
    item = Gtk.MenuItem(label="Quit")
    item.connect("activate", lambda *_: _emit("quit"))
    item.show()
    menu.append(item)
    indicator.set_menu(menu)

    def _stdin_dead(*_):
        Gtk.main_quit()
        return False

    GLib.io_add_watch(sys.stdin.fileno(), GLib.IO_HUP | GLib.IO_ERR, _stdin_dead)
    _emit("ready")
    Gtk.main()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
