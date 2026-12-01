#![allow(improper_ctypes_definitions)]
use crate::macos::common::*;
use crate::rdev::{Event, GrabError};
use cocoa::base::nil;
use cocoa::foundation::NSAutoreleasePool;
use core_graphics::event::{CGEvent, CGEventTapLocation, CGEventType};
use foreign_types::ForeignType;
use std::os::raw::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

static CALLBACK_FAILED: AtomicBool = AtomicBool::new(false);
thread_local! {
    static TAP: std::cell::Cell<CFMachPortRef> = const { std::cell::Cell::new(std::ptr::null()) };
    static CALLBACK: std::cell::RefCell<Option<Box<dyn FnMut(Event) -> Option<Event>>>> = std::cell::RefCell::new(None);
}

#[link(name = "Cocoa", kind = "framework")]
extern "C" {}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: CFRunLoopMode;
    fn CFRunLoopRunInMode(mode: CFRunLoopMode, seconds: f64, return_after_source: u8) -> i32;
    fn CFRunLoopRemoveSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFRunLoopMode);
    fn CFRelease(value: *const c_void);
}

unsafe extern "C" fn raw_callback(
    _proxy: CGEventTapProxy,
    _type: u32,
    cg_event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    if _type == CGEventType::TapDisabledByTimeout as u32 || _type == CGEventType::TapDisabledByUserInput as u32 {
        TAP.with(|tap| { if !tap.get().is_null() { CGEventTapEnable(tap.get(), true); } });
        return cg_event;
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| process_event(_type, cg_event))) {
        Ok(event) => event,
        Err(_) => { CALLBACK_FAILED.store(true, Ordering::Release); cg_event }
    }
}

unsafe fn process_event(_type: u32, cg_event: CGEventRef) -> CGEventRef {
    if cg_event.is_null() { return cg_event; }
    // The event belongs to Quartz. Borrow it for the callback without
    // releasing it or transferring ownership across the C ABI.
    let borrowed = std::mem::ManuallyDrop::new(CGEvent::from_ptr(cg_event.cast()));
    let opt = KEYBOARD_STATE.lock();
    if let Ok(mut keyboard) = opt {
        if let Some(event) = convert_native(_type, &borrowed, &mut keyboard) {
            let swallow = CALLBACK.with(|slot| slot.borrow_mut().as_mut().is_some_and(|callback| callback(event).is_none()));
            if swallow { return std::ptr::null_mut(); }
        }
    }
    cg_event
}

pub fn grab<T>(callback: T) -> Result<(), GrabError>
where
    T: FnMut(Event) -> Option<Event> + 'static,
{
    grab_while(callback, || true)
}

pub fn grab_while<T>(callback: T, running: impl Fn() -> bool) -> Result<(), GrabError>
where
    T: FnMut(Event) -> Option<Event> + 'static,
{
    unsafe {
        CALLBACK_FAILED.store(false, Ordering::Release);
        CALLBACK.with(|slot| *slot.borrow_mut() = Some(Box::new(callback)));
        let _pool = NSAutoreleasePool::new(nil);
        let tap = CGEventTapCreate(
            CGEventTapLocation::HID, // HID, Session, AnnotatedSession,
            kCGHeadInsertEventTap,
            CGEventTapOption::Default,
            kCGEventMaskForAllEvents,
            raw_callback,
            nil,
        );
        if tap.is_null() {
            CALLBACK.with(|slot| *slot.borrow_mut() = None);
            return Err(GrabError::EventTapError);
        }
        TAP.with(|current| current.set(tap));
        let _loop = CFMachPortCreateRunLoopSource(nil, tap, 0);
        if _loop.is_null() {
            CFRelease(tap);
            CALLBACK.with(|slot| *slot.borrow_mut() = None);
            return Err(GrabError::LoopSourceError);
        }

        let current_loop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(current_loop, _loop, kCFRunLoopCommonModes);

        CGEventTapEnable(tap, true);
        while running() && !CALLBACK_FAILED.load(Ordering::Acquire) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0);
        }
        CGEventTapEnable(tap, false);
        TAP.with(|current| current.set(std::ptr::null()));
        CFRunLoopRemoveSource(current_loop, _loop, kCFRunLoopCommonModes);
        CFRelease(_loop.cast());
        CFRelease(tap);
        CALLBACK.with(|slot| *slot.borrow_mut() = None);
    }
    if CALLBACK_FAILED.load(Ordering::Acquire) { return Err(GrabError::EventTapError); }
    Ok(())
}
