//! Canonical key identity: `(vk, scan, extended)` — the same triple Windows
//! LL hooks emit, which is also what the Python app put on the wire. evdev
//! codes map onto it 1:1 for base AT keys (kernel identity: evdev == set-1
//! scan), so this table is the Linux port of `linux_input.py::LINUX_KEYS`.
//!
//! Per requirement 6 this is the *physical position* format — the receiver
//! re-maps it into its own native layout. The Windows and macOS side tables
//! land in M6; presets live here because both directions use them.

/// evdev key code → `(vk, scan, extended)`.
pub fn evdev_to_wire(code: u16) -> Option<(u16, u16, bool)> {
    let (vk, scan, ext) = match code {
        1 => (0x1B, 0x01, false),                 // ESC
        2..=10 => (0x31 + code - 2, code, false), // 1..9
        11 => (0x30, 0x0B, false),                // 0
        12 => (0xBD, 0x0C, false),                // MINUS
        13 => (0xBB, 0x0D, false),                // EQUAL
        14 => (0x08, 0x0E, false),                // BACKSPACE
        15 => (0x09, 0x0F, false),                // TAB
        // Q..P
        16 => (0x51, 16, false),
        17 => (0x57, 17, false),
        18 => (0x45, 18, false),
        19 => (0x52, 19, false),
        20 => (0x54, 20, false),
        21 => (0x59, 21, false),
        22 => (0x55, 22, false),
        23 => (0x49, 23, false),
        24 => (0x4F, 24, false),
        25 => (0x50, 25, false),
        26 => (0xDB, 0x1A, false), // LEFTBRACE
        27 => (0xDD, 0x1B, false), // RIGHTBRACE
        28 => (0x0D, 0x1C, false), // ENTER
        29 => (0xA2, 0x1D, false), // LEFTCTRL
        // A..L
        30..=38 => (0x41 + code - 30, code, false),
        39 => (0xBA, 0x27, false), // SEMICOLON
        40 => (0xDE, 0x28, false), // APOSTROPHE
        41 => (0xC0, 0x29, false), // GRAVE
        42 => (0xA0, 0x2A, false), // LEFTSHIFT
        43 => (0xDC, 0x2B, false), // BACKSLASH
        // Z..M
        44..=50 => (0x5A + code - 44, code, false),
        51 => (0xBC, 0x33, false),                  // COMMA
        52 => (0xBE, 0x34, false),                  // DOT
        53 => (0xBF, 0x35, false),                  // SLASH
        54 => (0xA1, 0x36, false),                  // RIGHTSHIFT
        55 => (0x6A, 0x37, false),                  // KPASTERISK
        56 => (0xA4, 0x38, false),                  // LEFTALT
        57 => (0x20, 0x39, false),                  // SPACE
        58 => (0x14, 0x3A, false),                  // CAPSLOCK
        59..=68 => (0x70 + code - 59, code, false), // F1..F10
        69 => (0x90, 0x45, false),                  // NUMLOCK
        70 => (0x91, 0x46, false),                  // SCROLLLOCK
        71..=73 => (0x67 + code - 71, code, false), // KP7..KP9
        74 => (0x6D, 0x4A, false),                  // KPMINUS
        75..=77 => (0x64 + code - 75, code, false), // KP4..KP6
        78 => (0x6B, 0x4E, false),                  // KPPLUS
        79..=81 => (0x61 + code - 79, code, false), // KP1..KP3
        82 => (0x60, 0x52, false),                  // KP0
        83 => (0x6E, 0x53, false),                  // KPDOT
        86 => (0xE2, 0x56, false),                  // 102ND (ISO <>)
        87 => (0x7A, 0x57, false),                  // F11
        88 => (0x7B, 0x58, false),                  // F12
        96 => (0x0D, 0x1C, true),                   // KPENTER
        97 => (0xA3, 0x1D, true),                   // RIGHTCTRL
        98 => (0x6F, 0x35, true),                   // KPSLASH
        99 => (0x2C, 0x37, true),                   // SYSRQ → PrintScreen
        100 => (0xA5, 0x38, true),                  // RIGHTALT
        102 => (0x24, 0x47, true),                  // HOME
        103 => (0x26, 0x48, true),                  // UP
        104 => (0x21, 0x49, true),                  // PAGEUP
        105 => (0x25, 0x4B, true),                  // LEFT
        106 => (0x27, 0x4D, true),                  // RIGHT
        107 => (0x23, 0x4F, true),                  // END
        108 => (0x28, 0x50, true),                  // DOWN
        109 => (0x22, 0x51, true),                  // PAGEDOWN
        110 => (0x2D, 0x52, true),                  // INSERT
        111 => (0x2E, 0x53, true),                  // DELETE
        113 => (0xAD, 0x20, true),                  // MUTE
        114 => (0xAE, 0x2E, true),                  // VOLUMEDOWN
        115 => (0xAF, 0x30, true),                  // VOLUMEUP
        119 => (0x13, 0x45, false),                 // PAUSE
        125 => (0x5B, 0x5B, true),                  // LEFTMETA
        126 => (0x5C, 0x5C, true),                  // RIGHTMETA
        127 => (0x5D, 0x5D, true),                  // COMPOSE → Menu
        140 => (0xB7, 0x21, true),                  // CALC
        142 => (0x5F, 0x5F, true),                  // SLEEP
        155 => (0xB4, 0x6C, true),                  // MAIL
        163 => (0xB0, 0x19, true),                  // NEXTSONG
        164 => (0xB3, 0x22, true),                  // PLAYPAUSE
        165 => (0xB1, 0x10, true),                  // PREVIOUSSONG
        166 => (0xB2, 0x24, true),                  // STOPCD
        172 => (0xAC, 0x32, true),                  // HOMEPAGE
        183..=194 => (0x7C + code - 183, 0, false), // F13..F24
        _ => return None,
    };
    Some((vk, scan, ext))
}

/// Wire `(vk, scan, extended)` → evdev code to inject. Prefers the full
/// triple (NumLock and Pause share `(0x45, false)` — only VK separates
/// them), then `(scan, extended)`, then vk alone.
pub fn wire_to_evdev(vk: u16, scan: u16, extended: bool) -> Option<u16> {
    let mut by_scan = None;
    let mut by_vk = None;
    for code in 0u16..=767 {
        let Some((vk2, scan2, ext2)) = evdev_to_wire(code) else {
            continue;
        };
        if vk2 == vk && scan2 == scan && ext2 == extended && scan2 != 0 {
            return Some(code);
        }
        if scan2 == scan && ext2 == extended && scan2 != 0 && by_scan.is_none() {
            by_scan = Some(code);
        }
        if vk2 == vk && by_vk.is_none() {
            by_vk = Some(code);
        }
    }
    by_scan.or(by_vk)
}
