//! Keep the host's pointer feel identical while Precy holds the input grab.
//!
//! The grab forwards events through uinput clones of each device. X sees the
//! clones as new devices and starts them on libinput defaults until the
//! desktop's settings daemon catches up, which feels like a sensitivity or
//! acceleration jump at session start. Copying every writable `libinput *`
//! property from the original device onto its clone removes that gap.

use std::{collections::HashMap, ffi::CStr, os::raw::c_int, time::Duration};
use x11::{xinput2, xlib};

unsafe extern "C" fn ignore_errors(_: *mut xlib::Display, _: *mut xlib::XErrorEvent) -> c_int {
    0
}

pub fn mirror_clone_settings() {
    let _ = std::thread::Builder::new()
        .name("precy-input-settings".into())
        .spawn(|| {
            let mut done: Vec<String> = Vec::new();
            for attempt in 0..60 {
                std::thread::sleep(Duration::from_millis(if attempt == 0 { 30 } else { 50 }));
                let clones = rdev::grab_clones();
                if clones.is_empty() {
                    continue;
                }
                let copied = unsafe { copy_all(&clones, &mut done) };
                if copied.is_none() {
                    return;
                }
                // Stop once every clone X knows about has been handled and
                // nothing new appeared for a little while.
                if attempt > 10 && done.len() >= clones.len() {
                    return;
                }
            }
        });
}

unsafe fn property_string(display: *mut xlib::Display, device: c_int, name: &CStr) -> Option<String> {
    let atom = xlib::XInternAtom(display, name.as_ptr(), xlib::True);
    if atom == 0 {
        return None;
    }
    let (mut kind, mut format, mut items, mut after) = (0, 0, 0, 0);
    let mut data: *mut u8 = std::ptr::null_mut();
    let status = xinput2::XIGetProperty(
        display, device, atom, 0, 1024, xlib::False, 0, &mut kind, &mut format, &mut items, &mut after,
        &mut data,
    );
    if status != 0 || data.is_null() {
        return None;
    }
    let text = (format == 8)
        .then(|| String::from_utf8_lossy(std::slice::from_raw_parts(data, items as usize)).trim_end_matches('\0').to_owned());
    xlib::XFree(data.cast());
    text
}

unsafe fn copy_properties(display: *mut xlib::Display, from: c_int, to: c_int) -> usize {
    let mut count = 0;
    let atoms = xinput2::XIListProperties(display, from, &mut count);
    if atoms.is_null() {
        return 0;
    }
    let mut copied = 0;
    for &atom in std::slice::from_raw_parts(atoms, count as usize) {
        let raw = xlib::XGetAtomName(display, atom);
        if raw.is_null() {
            continue;
        }
        let name = CStr::from_ptr(raw).to_string_lossy().into_owned();
        xlib::XFree(raw.cast());
        let writable = name.starts_with("libinput ")
            && !name.contains("Default")
            && !name.contains("Available")
            || name == "Coordinate Transformation Matrix";
        if !writable {
            continue;
        }
        let (mut kind, mut format, mut items, mut after) = (0, 0, 0, 0);
        let mut data: *mut u8 = std::ptr::null_mut();
        if xinput2::XIGetProperty(
            display, from, atom, 0, 4096, xlib::False, 0, &mut kind, &mut format, &mut items, &mut after,
            &mut data,
        ) != 0
            || data.is_null()
        {
            continue;
        }
        xinput2::XIChangeProperty(display, to, atom, kind, format, xlib::PropModeReplace, data, items as c_int);
        xlib::XFree(data.cast());
        copied += 1;
    }
    xlib::XFree(atoms.cast());
    copied
}

unsafe fn copy_all(clones: &[(String, String)], done: &mut Vec<String>) -> Option<()> {
    let display = xlib::XOpenDisplay(std::ptr::null());
    if display.is_null() {
        return None;
    }
    xlib::XSetErrorHandler(Some(ignore_errors));
    let mut count = 0;
    let devices = xinput2::XIQueryDevice(display, xinput2::XIAllDevices, &mut count);
    let mut by_node: HashMap<String, Vec<c_int>> = HashMap::new();
    if !devices.is_null() {
        for info in std::slice::from_raw_parts(devices, count as usize) {
            if !matches!(info._use, xinput2::XISlavePointer | xinput2::XISlaveKeyboard | xinput2::XIFloatingSlave) {
                continue;
            }
            if let Some(node) = property_string(display, info.deviceid, c"Device Node") {
                by_node.entry(node).or_default().push(info.deviceid);
            }
        }
        xinput2::XIFreeDeviceInfo(devices);
    }
    for (original, clone) in clones {
        if done.contains(clone) {
            continue;
        }
        let (Some(sources), Some(targets)) = (by_node.get(original), by_node.get(clone)) else {
            continue;
        };
        // A combo device appears once as pointer and once as keyboard.
        for (&from, &to) in sources.iter().zip(targets.iter()) {
            copy_properties(display, from, to);
        }
        done.push(clone.clone());
    }
    xlib::XSync(display, xlib::False);
    xlib::XCloseDisplay(display);
    Some(())
}
