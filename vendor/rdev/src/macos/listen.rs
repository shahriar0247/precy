#![allow(improper_ctypes_definitions)]
use crate::macos::common::*;
use crate::rdev::{Event, ListenError};
use cocoa::base::nil;
use cocoa::foundation::NSAutoreleasePool;
use core_graphics::event::{CGEvent, CGEventTapLocation};
use foreign_types::ForeignType;
use std::os::raw::c_void;

thread_local! {
    static CALLBACK: std::cell::RefCell<Option<Box<dyn FnMut(Event)>>> = std::cell::RefCell::new(None);
}

#[link(name = "Cocoa", kind = "framework")]
extern "C" {}

unsafe extern "C" fn raw_callback(
    _proxy: CGEventTapProxy,
    _type: u32,
    cg_event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| process_event(_type, cg_event))).unwrap_or(cg_event)
}

unsafe fn process_event(_type: u32, cg_event: CGEventRef) -> CGEventRef {
    if cg_event.is_null() { return cg_event; }
    let borrowed = std::mem::ManuallyDrop::new(CGEvent::from_ptr(cg_event.cast()));
    let opt = KEYBOARD_STATE.lock();
    if let Ok(mut keyboard) = opt {
        if let Some(event) = convert_native(_type, &borrowed, &mut keyboard) {
            CALLBACK.with(|slot| { if let Some(callback) = slot.borrow_mut().as_mut() { callback(event); } });
        }
    }
    // println!("Event ref END {:?}", cg_event_ptr);
    // cg_event_ptr
    cg_event
}

pub fn listen<T>(callback: T) -> Result<(), ListenError>
where
    T: FnMut(Event) + 'static,
{
    unsafe {
        CALLBACK.with(|slot| *slot.borrow_mut() = Some(Box::new(callback)));
        let _pool = NSAutoreleasePool::new(nil);
        let tap = CGEventTapCreate(
            CGEventTapLocation::HID, // HID, Session, AnnotatedSession,
            kCGHeadInsertEventTap,
            CGEventTapOption::ListenOnly,
            kCGEventMaskForAllEvents,
            raw_callback,
            nil,
        );
        if tap.is_null() {
            return Err(ListenError::EventTapError);
        }
        let _loop = CFMachPortCreateRunLoopSource(nil, tap, 0);
        if _loop.is_null() {
            return Err(ListenError::LoopSourceError);
        }

        let current_loop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(current_loop, _loop, kCFRunLoopCommonModes);

        CGEventTapEnable(tap, true);
        CFRunLoopRun();
    }
    Ok(())
}
