//! Settings pages — the Python `ControlPanel`'s option surface, as
//! `adw::PreferencesPage`s. Widgets read from / write into the shared
//! `Rc<RefCell<Config>>`; Apply & reconnect persists + restarts.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

use crate::config::Config;
use crate::gui_canvas::Topology;

// ---------------------------------------------------------------------------
// Row builders
// ---------------------------------------------------------------------------

fn spin(title: &str, sub: &str, min: f64, max: f64, step: f64, digits: u32) -> adw::SpinRow {
    let adj = gtk::Adjustment::new(min, min, max, step, step * 10.0, 0.0);
    adw::SpinRow::builder()
        .title(title)
        .subtitle(sub)
        .adjustment(&adj)
        .digits(digits)
        .build()
}

fn combo(title: &str, sub: &str, items: &[&str]) -> adw::ComboRow {
    let model = gtk::StringList::new(items);
    adw::ComboRow::builder()
        .title(title)
        .subtitle(sub)
        .model(&model)
        .build()
}

fn switch(title: &str, sub: &str) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(sub).build()
}

fn entry(title: &str) -> adw::EntryRow {
    adw::EntryRow::builder().title(title).build()
}

fn combo_set(row: &adw::ComboRow, items: &[&str], current: &str) {
    if let Some(i) = items.iter().position(|i| *i == current) {
        row.set_selected(i as u32);
    }
}

fn combo_get(row: &adw::ComboRow, items: &[&str]) -> String {
    items
        .get(row.selected() as usize)
        .unwrap_or(&items[0])
        .to_string()
}

// ---------------------------------------------------------------------------
// Bound widget set — collect()/load() shuttle widget state ⇄ Config
// ---------------------------------------------------------------------------

pub struct Fields {
    // role + connection (host)
    pub role: adw::ComboRow,
    pub mouse_hz: adw::ComboRow,
    pub port: adw::SpinRow,
    pub discovery: adw::SwitchRow,
    pub peer: adw::EntryRow,
    pub ssh_target: adw::EntryRow,
    // inputs
    pub mouse_mode: adw::ComboRow,
    pub gain: adw::SpinRow,
    pub touchpad_gain: adw::SpinRow,
    pub scroll_gain_x: adw::SpinRow,
    pub scroll_gain_y: adw::SpinRow,
    pub scroll_mode: adw::ComboRow,
    pub scroll_invert_x: adw::SwitchRow,
    pub scroll_invert_y: adw::SwitchRow,
    pub gesture_bridge: adw::SwitchRow,
    pub native_touchpad: adw::SwitchRow,
    // keys
    pub mac_layout: adw::SwitchRow,
    pub keymap_preset: adw::ComboRow,
    pub keymap_src: gtk::DropDown,
    pub keymap_dst: gtk::DropDown,
    pub keymap_list: gtk::ListBox,
    // tweaks
    pub smooth_scroll: adw::SwitchRow,
    pub smooth_scroll_ms: adw::SpinRow,
    pub smooth_scroll_hz: adw::ComboRow,
    pub windows_home_end: adw::SwitchRow,
    pub windows_word_nav: adw::SwitchRow,
    pub win_mouse_accel_off: adw::SwitchRow,
    pub win_lock_on_return: adw::SwitchRow,
    // sharing
    pub clipboard_enabled: adw::SwitchRow,
    pub clipboard_max_mb: adw::SpinRow,
    pub mac_mode: adw::SwitchRow,
    pub lock_sync: adw::SwitchRow,
    pub emergency_escape_seconds: adw::SpinRow,
    // client role
    pub client_host: adw::EntryRow,
    pub client_port: adw::SpinRow,
    pub client_name: adw::EntryRow,
    pub client_side: adw::ComboRow,
    pub pair_text: gtk::TextView,
    pub export_btn: gtk::Button,
    pub import_btn: gtk::Button,
    pub paste_btn: gtk::Button,
    pub portal_btn: gtk::Button,
}

const HZS: &[&str] = &["60", "120", "144", "240", "500", "1000"];
const SIDES: &[&str] = &["left", "right", "top", "bottom"];
const MOUSE_MODES: &[&str] = &["raw", "system"];
const SCROLL_MODES: &[&str] = &["pixel", "line"];
const PRESETS: &[&str] = &["native", "option_cmd", "ctrl_cmd", "mac_layout"];
const SCROLL_HZS: &[&str] = &["60", "120", "144", "240"];
const ROLES: &[&str] = &["Host — share my input", "Client — be controlled"];

/// PC physical keys (Windows VK names — port of `SOURCE_KEYS`).
const SRC_KEYS: &[&str] = &[
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "F13",
    "F14",
    "F15",
    "F16",
    "Backspace",
    "Tab",
    "Enter",
    "CapsLock",
    "Escape",
    "Space",
    "PageUp",
    "PageDown",
    "End",
    "Home",
    "Left",
    "Up",
    "Right",
    "Down",
    "Insert",
    "Delete",
    "LeftWindows",
    "RightWindows",
    "Menu",
    "LeftShift",
    "RightShift",
    "LeftCtrl",
    "RightCtrl",
    "LeftAlt",
    "RightAlt",
    "NumLock",
    "ScrollLock",
    "VolumeMute",
    "VolumeDown",
    "VolumeUp",
    "NextTrack",
    "PreviousTrack",
    "PlayPause",
    "PrintScreen",
    "Pause",
    "Semicolon",
    "Equal",
    "Comma",
    "Minus",
    "Period",
    "Slash",
    "Backquote",
    "LeftBracket",
    "Backslash",
    "RightBracket",
    "Quote",
];

/// Mac destination keys (port of `TARGET_KEYS`).
const DST_KEYS: &[&str] = &[
    "Disabled",
    "Command",
    "RightCommand",
    "Control",
    "RightControl",
    "Option",
    "RightOption",
    "Shift",
    "Fn",
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "Backspace",
    "Tab",
    "Enter",
    "Escape",
    "Space",
    "PageUp",
    "PageDown",
    "End",
    "Home",
    "Left",
    "Up",
    "Right",
    "Down",
    "Delete",
    "NumpadEnter",
    "VolumeMute",
    "VolumeDown",
    "VolumeUp",
    "PlayPause",
    "Semicolon",
    "Equal",
    "Comma",
    "Minus",
    "Period",
    "Slash",
    "Backquote",
    "LeftBracket",
    "Backslash",
    "RightBracket",
    "Quote",
];

pub struct Pages {
    pub stack: adw::ViewStack,
    pub fields: Fields,
    pub topology: Topology,
    /// Widgets shown only in the host role (Python `_host_widgets`).
    host_only: Vec<gtk::Widget>,
    /// Shown only in the client role.
    client_only: Vec<gtk::Widget>,
    pub client_list: gtk::ListBox,
}

pub fn build(cfg: Rc<RefCell<Config>>) -> Pages {
    let c = cfg.borrow();
    let stack = adw::ViewStack::new();
    let mut host_only: Vec<gtk::Widget> = Vec::new();
    let mut client_only: Vec<gtk::Widget> = Vec::new();

    // =========================================================================
    // Connection page — role, layout canvas, link settings, pairing
    // =========================================================================
    let conn = adw::PreferencesPage::new();

    let machine = adw::PreferencesGroup::builder()
        .title("This machine")
        .build();
    let role = combo("Role", "Both machines run the same app — pick once", ROLES);
    machine.add(&role);
    conn.add(&machine);

    let layout = adw::PreferencesGroup::builder()
        .title("Client layout")
        .description(
            "Drag each client box to the edge where its screen sits — it snaps flush, \
             corners included. Double-click a box to rename, right-click to remove.",
        )
        .build();
    let topology = Topology::new(cfg.clone());
    let frame = gtk::Frame::builder()
        .child(&topology.widget)
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    layout.add(&frame);

    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    tools.set_margin_start(12);
    tools.set_margin_bottom(10);
    let add_btn = gtk::Button::with_label("Add client");
    let rm_btn = gtk::Button::with_label("Remove selected");
    let zi = gtk::Button::with_label("Zoom in");
    let zo = gtk::Button::with_label("Zoom out");
    let fit = gtk::Button::with_label("Fit");
    {
        let t = topology.clone();
        add_btn.connect_clicked(move |_| t.add_peer());
        let t = topology.clone();
        rm_btn.connect_clicked(move |_| t.remove_selected());
        let t = topology.clone();
        zi.connect_clicked(move |_| t.zoom_step(0.25));
        let t = topology.clone();
        zo.connect_clicked(move |_| t.zoom_step(-0.25));
        let t = topology.clone();
        fit.connect_clicked(move |_| t.zoom_reset());
    }
    for b in [&add_btn, &rm_btn, &zi, &zo, &fit] {
        tools.append(b);
    }
    layout.add(&tools);

    let client_list = gtk::ListBox::new();
    client_list.add_css_class("boxed-list");
    client_list.set_selection_mode(gtk::SelectionMode::None);
    let clients_group = adw::PreferencesGroup::builder()
        .title("Connected clients")
        .build();
    clients_group.add(&client_list);
    conn.add(&layout);
    conn.add(&clients_group);
    host_only.push(layout.upcast());
    host_only.push(clients_group.upcast());

    let link_group = adw::PreferencesGroup::builder().title("Connection").build();
    let mouse_hz = combo("Mouse update limit (Hz)", "", HZS);
    combo_set(&mouse_hz, HZS, &c.host.mouse_hz.to_string());
    let port = spin("Host port", "", 1024.0, 65533.0, 1.0, 0);
    port.set_value(c.host.port as f64);
    let discovery = switch(
        "Advertise on the local network",
        "mDNS discovery — clients can find this host automatically",
    );
    discovery.set_active(c.host.discovery);
    let tls_note = adw::ActionRow::builder()
        .title("Encrypted connection")
        .subtitle("Always on — every link is DTLS 1.3 with a pinned certificate")
        .build();
    link_group.add(&mouse_hz);
    link_group.add(&port);
    link_group.add(&discovery);
    link_group.add(&tls_note);
    let peer = entry("Client address");
    peer.set_text(&c.host.peer);
    let ssh_target = entry("Client SSH target");
    ssh_target.set_text(&c.host.ssh_target);
    link_group.add(&peer);
    link_group.add(&ssh_target);
    let portal_row = adw::ActionRow::builder()
        .title("Compositor edge detection")
        .subtitle(
            "On Wayland, asks the compositor for exact edge crossings — \
             approve the system dialog once",
        )
        .build();
    let portal_btn = gtk::Button::with_label("Ask for permission");
    portal_btn.set_valign(gtk::Align::Center);
    portal_row.add_suffix(&portal_btn);
    link_group.add(&portal_row);
    conn.add(&link_group);
    host_only.push(link_group.upcast());

    // --- pairing (both roles) -------------------------------------------------
    let pair_group = adw::PreferencesGroup::builder()
        .title("Pairing")
        .description(
            "Host: export the pairing file and open it on the client. \
             Client: paste the pairing JSON or import the file.",
        )
        .build();
    let pair_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    pair_row.set_margin_start(12);
    pair_row.set_margin_top(10);
    pair_row.set_margin_bottom(10);
    let export_btn = gtk::Button::with_label("Export pairing file…");
    pair_row.append(&export_btn);
    pair_group.add(&pair_row);
    host_only.push(pair_row.clone().upcast());

    let client_host = entry("Host address (IP or name)");
    client_host.set_text(c.client.host.as_deref().unwrap_or(""));
    let client_port = spin("Host port", "", 1024.0, 65533.0, 1.0, 0);
    client_port.set_value(c.client.port as f64);
    let client_name = entry("This machine's name (shown on the host)");
    client_name.set_text(c.client.name.as_deref().unwrap_or(""));
    let client_side = combo("Host enters from this edge", "", SIDES);
    combo_set(&client_side, SIDES, &c.client.side);
    let import_btn = gtk::Button::with_label("Choose pairing file…");
    import_btn.set_margin_start(12);
    let pair_text = gtk::TextView::new();
    pair_text.set_monospace(true);
    pair_text.set_height_request(72);
    let pair_frame = gtk::Frame::builder()
        .child(&pair_text)
        .margin_start(12)
        .margin_end(12)
        .margin_top(8)
        .build();
    let paste_btn = gtk::Button::with_label("Import pasted JSON");
    paste_btn.set_margin_start(12);
    paste_btn.set_margin_top(6);
    paste_btn.set_margin_bottom(10);
    pair_group.add(&client_host);
    pair_group.add(&client_port);
    pair_group.add(&client_name);
    pair_group.add(&client_side);
    pair_group.add(&import_btn);
    pair_group.add(&pair_frame);
    pair_group.add(&paste_btn);
    for w in [
        client_host.clone().upcast::<gtk::Widget>(),
        client_port.clone().upcast(),
        client_name.clone().upcast(),
        client_side.clone().upcast(),
        import_btn.clone().upcast(),
        pair_frame.clone().upcast(),
        paste_btn.clone().upcast(),
    ] {
        w.set_visible(false);
        client_only.push(w);
    }
    conn.add(&pair_group);

    stack.add_titled_with_icon(
        &conn,
        Some("connection"),
        "Connection",
        "network-workgroup-symbolic",
    );

    // =========================================================================
    // Inputs page
    // =========================================================================
    let inputs = adw::PreferencesPage::new();
    let input_group = adw::PreferencesGroup::builder().title("Pointer").build();
    let mouse_mode = combo(
        "Relative movement source",
        "Raw: linear motion, no acceleration. System: OS-accelerated.",
        MOUSE_MODES,
    );
    combo_set(&mouse_mode, MOUSE_MODES, &c.host.mouse_mode);
    let gain = spin("Pointer sensitivity", "", 0.1, 5.0, 0.1, 1);
    gain.set_value(c.host.gain);
    let touchpad_gain = spin("Touchpad sensitivity", "", 0.1, 5.0, 0.1, 1);
    touchpad_gain.set_value(c.host.touchpad_gain);
    input_group.add(&mouse_mode);
    input_group.add(&gain);
    input_group.add(&touchpad_gain);
    inputs.add(&input_group);

    let scroll_group = adw::PreferencesGroup::builder().title("Scrolling").build();
    let scroll_gain_y = spin("Vertical scroll sensitivity", "", 0.1, 5.0, 0.1, 1);
    scroll_gain_y.set_value(c.host.scroll_gain_y);
    let scroll_gain_x = spin("Horizontal scroll sensitivity", "", 0.1, 5.0, 0.1, 1);
    scroll_gain_x.set_value(c.host.scroll_gain_x);
    let scroll_mode = combo("Scroll units", "", SCROLL_MODES);
    combo_set(&scroll_mode, SCROLL_MODES, &c.host.scroll_mode);
    let scroll_invert_y = switch("Reverse vertical scrolling", "");
    scroll_invert_y.set_active(c.host.scroll_invert_y);
    let scroll_invert_x = switch("Reverse horizontal scrolling", "");
    scroll_invert_x.set_active(c.host.scroll_invert_x);
    scroll_group.add(&scroll_gain_y);
    scroll_group.add(&scroll_gain_x);
    scroll_group.add(&scroll_mode);
    scroll_group.add(&scroll_invert_y);
    scroll_group.add(&scroll_invert_x);
    inputs.add(&scroll_group);

    let gesture_group = adw::PreferencesGroup::builder()
        .title("Gestures")
        .description(
            "Gesture bridge: Ctrl+Win+Left/Right → Mac desktops, Win+Tab → \
             Mission Control, Win+D → Show Desktop. Native swipes: four-finger \
             left/right switch Mac desktops.",
        )
        .build();
    let gesture_bridge = switch("Bridge desktop gesture shortcuts to Mac", "");
    gesture_bridge.set_active(c.host.gesture_bridge);
    let native_touchpad = switch(
        "Native four-finger swipe recognition",
        "Experimental — raw finger contacts are not forwarded",
    );
    native_touchpad.set_active(c.host.native_touchpad);
    gesture_group.add(&gesture_bridge);
    gesture_group.add(&native_touchpad);
    inputs.add(&gesture_group);
    host_only.push(input_group.upcast());
    host_only.push(scroll_group.upcast());
    host_only.push(gesture_group.upcast());
    stack.add_titled_with_icon(&inputs, Some("inputs"), "Inputs", "input-mouse-symbolic");

    // =========================================================================
    // Keys page
    // =========================================================================
    let keys = adw::PreferencesPage::new();
    let preset_group = adw::PreferencesGroup::builder()
        .title("Keyboard layout")
        .description(
            "The Mac layout is on by default — Alt → ⌘ Command, Win → ⌥ Option; \
             Ctrl stays Control. Physical Esc always keeps emergency stop.",
        )
        .build();
    let mac_layout = switch("Mac keyboard layout", "Alt → ⌘ Command · Win → ⌥ Option");
    mac_layout.set_active(matches!(
        c.host.keymap_preset.as_deref(),
        Some("option_cmd") | Some("mac_layout")
    ));
    let keymap_preset = combo("Advanced keyboard preset", "", PRESETS);
    combo_set(
        &keymap_preset,
        PRESETS,
        c.host.keymap_preset.as_deref().unwrap_or("option_cmd"),
    );
    preset_group.add(&mac_layout);
    preset_group.add(&keymap_preset);
    keys.add(&preset_group);

    let remap_group = adw::PreferencesGroup::builder()
        .title("Custom remaps")
        .description("PC physical key → destination key. Overrides the preset.")
        .build();
    let keymap_list = gtk::ListBox::new();
    keymap_list.add_css_class("boxed-list");
    keymap_list.set_selection_mode(gtk::SelectionMode::Single);
    remap_group.add(&keymap_list);

    let edit_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    edit_row.set_margin_start(12);
    edit_row.set_margin_top(8);
    edit_row.set_margin_bottom(10);
    let keymap_src =
        gtk::DropDown::new(Some(gtk::StringList::new(SRC_KEYS)), gtk::Expression::NONE);
    let keymap_dst =
        gtk::DropDown::new(Some(gtk::StringList::new(DST_KEYS)), gtk::Expression::NONE);
    let arrow = gtk::Label::new(Some("→"));
    let add_map = gtk::Button::with_label("Add / replace");
    let rm_map = gtk::Button::with_label("Remove selected");
    edit_row.append(&keymap_src);
    edit_row.append(&arrow);
    edit_row.append(&keymap_dst);
    edit_row.append(&add_map);
    edit_row.append(&rm_map);
    remap_group.add(&edit_row);
    keys.add(&remap_group);
    host_only.push(preset_group.upcast());
    host_only.push(remap_group.upcast());
    stack.add_titled_with_icon(&keys, Some("keys"), "Keys", "input-keyboard-symbolic");

    // =========================================================================
    // Tweaks page
    // =========================================================================
    let tweaks = adw::PreferencesPage::new();
    let mac_group = adw::PreferencesGroup::builder()
        .title("Mac client tweaks")
        .description("Travel inside the activation event — macOS clients only.")
        .build();
    let smooth_scroll = switch(
        "Smooth scrolling on the Mac",
        "Wheel motion only — pointer and keys stay immediate",
    );
    smooth_scroll.set_active(c.host.smooth_scroll);
    let smooth_scroll_ms = spin(
        "Scroll smoothing strength (ms)",
        "Lower feels more direct",
        10.0,
        150.0,
        5.0,
        0,
    );
    smooth_scroll_ms.set_value(c.host.smooth_scroll_ms as f64);
    let smooth_scroll_hz = combo("Scroll animation rate (Hz)", "", SCROLL_HZS);
    combo_set(
        &smooth_scroll_hz,
        SCROLL_HZS,
        &c.host.smooth_scroll_hz.to_string(),
    );
    let windows_home_end = switch("Windows-style Home / End", "Start / end of line");
    windows_home_end.set_active(c.host.windows_home_end);
    let windows_word_nav = switch(
        "Windows-style Ctrl+arrows / Backspace",
        "Move / delete words",
    );
    windows_word_nav.set_active(c.host.windows_word_nav);
    mac_group.add(&smooth_scroll);
    mac_group.add(&smooth_scroll_ms);
    mac_group.add(&smooth_scroll_hz);
    mac_group.add(&windows_home_end);
    mac_group.add(&windows_word_nav);
    tweaks.add(&mac_group);

    let win_group = adw::PreferencesGroup::builder()
        .title("Windows client tweaks")
        .description("Apply only while the client is controlled.")
        .build();
    let win_mouse_accel_off = switch(
        "Turn off “Enhance pointer precision” while controlled",
        "Restored when sharing ends",
    );
    win_mouse_accel_off.set_active(c.host.win_mouse_accel_off);
    let win_lock_on_return = switch("Lock the Windows client when the cursor returns", "");
    win_lock_on_return.set_active(c.host.win_lock_on_return);
    win_group.add(&win_mouse_accel_off);
    win_group.add(&win_lock_on_return);
    tweaks.add(&win_group);
    host_only.push(mac_group.upcast());
    host_only.push(win_group.upcast());
    stack.add_titled_with_icon(
        &tweaks,
        Some("tweaks"),
        "Tweaks",
        "applications-engineering-symbolic",
    );

    // =========================================================================
    // Sharing page
    // =========================================================================
    let sharing = adw::PreferencesPage::new();
    let share_group = adw::PreferencesGroup::builder()
        .title("Clipboard and focus")
        .build();
    let clipboard_enabled = switch(
        "Share clipboard text and images",
        "Syncs over a separate encrypted connection — never overwrites on connect",
    );
    clipboard_enabled.set_active(c.host.clipboard_enabled);
    let clipboard_max_mb = spin("Maximum clipboard size (MiB)", "", 1.0, 512.0, 1.0, 0);
    clipboard_max_mb.set_value(c.host.clipboard_max_mb as f64);
    let mac_mode = switch(
        "Mac-style shortcuts on this PC",
        "Alt+C copy, Alt+Space search, Alt+Q quit, Alt+arrows Home/End",
    );
    mac_mode.set_active(c.host.mac_mode);
    let lock_sync = switch(
        "Lock the client when this PC locks",
        "Input is never shared on the lock screen",
    );
    lock_sync.set_active(c.host.lock_sync);
    let emergency_escape_seconds = spin(
        "Hold physical Esc to STOP (seconds)",
        "Releases input and prevents edge re-entry until restarted. Ctrl+Alt+F12 returns without stopping.",
        0.5,
        10.0,
        0.1,
        1,
    );
    emergency_escape_seconds.set_value(c.host.emergency_escape_seconds);
    share_group.add(&clipboard_enabled);
    share_group.add(&clipboard_max_mb);
    share_group.add(&mac_mode);
    share_group.add(&lock_sync);
    share_group.add(&emergency_escape_seconds);
    sharing.add(&share_group);
    host_only.push(share_group.upcast());
    stack.add_titled_with_icon(
        &sharing,
        Some("sharing"),
        "Sharing",
        "emblem-shared-symbolic",
    );

    let pages = Pages {
        stack,
        fields: Fields {
            role,
            mouse_hz,
            port,
            discovery,
            peer,
            ssh_target,
            mouse_mode,
            gain,
            touchpad_gain,
            scroll_gain_x,
            scroll_gain_y,
            scroll_mode,
            scroll_invert_x,
            scroll_invert_y,
            gesture_bridge,
            native_touchpad,
            mac_layout,
            keymap_preset,
            keymap_src,
            keymap_dst,
            keymap_list,
            smooth_scroll,
            smooth_scroll_ms,
            smooth_scroll_hz,
            windows_home_end,
            windows_word_nav,
            win_mouse_accel_off,
            win_lock_on_return,
            clipboard_enabled,
            clipboard_max_mb,
            mac_mode,
            lock_sync,
            emergency_escape_seconds,
            client_host,
            client_port,
            client_name,
            client_side,
            pair_text,
            export_btn,
            import_btn,
            paste_btn,
            portal_btn,
        },
        topology,
        host_only,
        client_only,
        client_list,
    };

    // --- keymap editor wiring -------------------------------------------------
    {
        let cfg2 = cfg.clone();
        let list = pages.fields.keymap_list.clone();
        let src = pages.fields.keymap_src.clone();
        let dst = pages.fields.keymap_dst.clone();
        add_map.connect_clicked(move |_| {
            let s = SRC_KEYS[src.selected() as usize].to_string();
            let d = DST_KEYS[dst.selected() as usize].to_string();
            cfg2.borrow_mut().host.keymap.insert(s, d);
            refresh_keymap(&list, &cfg2);
        });
        let cfg3 = cfg.clone();
        let list2 = pages.fields.keymap_list.clone();
        rm_map.connect_clicked(move |_| {
            if let Some(row) = list2.selected_row() {
                let i = row.index();
                list2.remove(&row);
                let mut cfg = cfg3.borrow_mut();
                let mut keys: Vec<String> = cfg.host.keymap.keys().cloned().collect();
                keys.sort();
                if let Some(k) = keys.get(i as usize) {
                    cfg.host.keymap.remove(k);
                }
            }
        });
        refresh_keymap(&pages.fields.keymap_list, &cfg);

        // mac-layout toggle ⇄ preset sync (Python toggle/sync pair)
        let preset_row = pages.fields.keymap_preset.clone();
        let toggle = pages.fields.mac_layout.clone();
        pages.fields.mac_layout.connect_active_notify(move |sw| {
            let preset = if sw.is_active() {
                "mac_layout"
            } else {
                "native"
            };
            combo_set(&preset_row, PRESETS, preset);
        });
        let toggle2 = toggle;
        pages
            .fields
            .keymap_preset
            .connect_selected_notify(move |row| {
                let p = combo_get(row, PRESETS);
                toggle2.set_active(matches!(p.as_str(), "option_cmd" | "mac_layout"));
            });
    }

    pages.set_role(c.role.as_deref().unwrap_or("host"));
    pages
}

fn refresh_keymap(list: &gtk::ListBox, cfg: &Rc<RefCell<Config>>) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let cfg = cfg.borrow();
    let mut rows: Vec<(&String, &String)> = cfg.host.keymap.iter().collect();
    rows.sort();
    for (src, dst) in rows {
        let row = adw::ActionRow::builder()
            .title(format!("{src} → {dst}"))
            .build();
        list.append(&row);
    }
}

impl Pages {
    /// Python `_host_widgets`/`client_frame` visibility split.
    pub fn set_role(&self, role: &str) {
        let is_host = role == "host";
        for w in &self.host_only {
            w.set_visible(is_host);
        }
        for w in &self.client_only {
            w.set_visible(!is_host);
        }
        let sel = if is_host { 0 } else { 1 };
        self.fields.role.set_selected(sel);
    }

    /// Widgets → Config (called by Apply & reconnect).
    pub fn collect(&self, cfg: &mut Config) {
        let f = &self.fields;
        let h = &mut cfg.host;
        cfg.role = Some(
            if f.role.selected() == 0 {
                "host"
            } else {
                "client"
            }
            .into(),
        );
        h.mouse_hz = combo_get(&f.mouse_hz, HZS).parse().unwrap_or(120);
        h.port = f.port.value() as u16;
        h.discovery = f.discovery.is_active();
        h.peer = f.peer.text().to_string();
        h.ssh_target = f.ssh_target.text().to_string();
        h.mouse_mode = combo_get(&f.mouse_mode, MOUSE_MODES);
        h.gain = f.gain.value();
        h.touchpad_gain = f.touchpad_gain.value();
        h.scroll_gain_x = f.scroll_gain_x.value();
        h.scroll_gain_y = f.scroll_gain_y.value();
        h.scroll_gain = h.scroll_gain_y;
        h.scroll_mode = combo_get(&f.scroll_mode, SCROLL_MODES);
        h.scroll_invert_x = f.scroll_invert_x.is_active();
        h.scroll_invert_y = f.scroll_invert_y.is_active();
        h.gesture_bridge = f.gesture_bridge.is_active();
        h.native_touchpad = f.native_touchpad.is_active();
        let preset = combo_get(&f.keymap_preset, PRESETS);
        h.keymap_preset = Some(preset.clone());
        h.swap_ctrl_cmd = preset == "ctrl_cmd";
        h.smooth_scroll = f.smooth_scroll.is_active();
        h.smooth_scroll_ms = f.smooth_scroll_ms.value() as u32;
        h.smooth_scroll_hz = combo_get(&f.smooth_scroll_hz, SCROLL_HZS)
            .parse()
            .unwrap_or(120);
        h.windows_home_end = f.windows_home_end.is_active();
        h.windows_word_nav = f.windows_word_nav.is_active();
        h.win_mouse_accel_off = f.win_mouse_accel_off.is_active();
        h.win_lock_on_return = f.win_lock_on_return.is_active();
        h.clipboard_enabled = f.clipboard_enabled.is_active();
        h.clipboard_max_mb = f.clipboard_max_mb.value() as u32;
        h.mac_mode = f.mac_mode.is_active();
        h.lock_sync = f.lock_sync.is_active();
        h.emergency_escape_seconds = f.emergency_escape_seconds.value();

        let c = &mut cfg.client;
        let host = f.client_host.text().to_string();
        c.host = if host.is_empty() { None } else { Some(host) };
        c.port = f.client_port.value() as u16;
        let name = f.client_name.text().to_string();
        c.name = if name.is_empty() { None } else { Some(name) };
        c.side = combo_get(&f.client_side, SIDES);
    }
}
