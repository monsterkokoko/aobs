//! WinEvent hooks: the OS tells us when windows appear, vanish, move or come
//! to the front. Callbacks arrive on the UI thread via the message pump and are
//! forwarded into the winit loop as user events.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinEv {
    Shown,
    Hidden,
    Destroyed,
    Moved,
    Foreground,
    Minimized,
    Restored,
    /// The user started / finished dragging or resizing a window.
    MoveStart,
    MoveEnd,
}

thread_local! {
    static PROXY: RefCell<Option<EventLoopProxy<UserEvent>>> = const { RefCell::new(None) };
}

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    time: u32,
) {
    if hwnd.0.is_null() || id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    let kind = match event {
        EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => WinEv::Shown,
        EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => WinEv::Hidden,
        EVENT_OBJECT_DESTROY => WinEv::Destroyed,
        EVENT_OBJECT_LOCATIONCHANGE => WinEv::Moved,
        EVENT_SYSTEM_FOREGROUND => WinEv::Foreground,
        EVENT_SYSTEM_MINIMIZESTART => WinEv::Minimized,
        EVENT_SYSTEM_MINIMIZEEND => WinEv::Restored,
        EVENT_SYSTEM_MOVESIZESTART => WinEv::MoveStart,
        EVENT_SYSTEM_MOVESIZEEND => WinEv::MoveEnd,
        _ => return,
    };
    PROXY.with(|p| {
        if let Some(p) = p.borrow().as_ref() {
            let _ = p.send_event(UserEvent::Win(kind, hwnd.0 as isize, time));
        }
    });
}

fn hook(min: u32, max: u32, pid: u32) -> Option<HWINEVENTHOOK> {
    let h = unsafe {
        SetWinEventHook(
            min,
            max,
            HMODULE::default(),
            Some(on_event),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    (!h.0.is_null()).then_some(h)
}

pub struct Hooks {
    global: Vec<HWINEVENTHOOK>,
    /// Location changes are noisy system-wide (the cursor alone fires them),
    /// so they are only watched for processes we cover.
    by_pid: HashMap<u32, HWINEVENTHOOK>,
}

impl Hooks {
    pub fn install(proxy: EventLoopProxy<UserEvent>) -> Self {
        PROXY.with(|p| *p.borrow_mut() = Some(proxy));
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        let global = ranges.iter().filter_map(|&(a, b)| hook(a, b, 0)).collect();
        Self { global, by_pid: HashMap::new() }
    }

    pub fn watch_pids(&mut self, pids: &HashSet<u32>) {
        self.by_pid.retain(|pid, h| {
            let keep = pids.contains(pid);
            if !keep {
                unsafe {
                    let _ = UnhookWinEvent(*h);
                }
            }
            keep
        });
        for &pid in pids {
            if !self.by_pid.contains_key(&pid) {
                if let Some(h) = hook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, pid) {
                    self.by_pid.insert(pid, h);
                }
            }
        }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for h in self.global.drain(..).chain(self.by_pid.drain().map(|(_, h)| h)) {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
    }
}
