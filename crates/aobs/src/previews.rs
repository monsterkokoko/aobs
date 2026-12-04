//! Taskbar hover previews. Each card in Explorer's preview popup is a live
//! DWM thumbnail of the real window, so a covered app shows up there in full
//! on the stream. The popup tells nobody which card is whose except through
//! accessibility (MSAA): its client is a list whose items are named after the
//! windows' titles and carry their screen rects.
//!
//! MSAA calls go out-of-process into Explorer, so they run on their own
//! thread (never stalling the UI thread, never re-entering it through a COM
//! message pump). While a popup is up the thread re-reads it every few
//! frames — cards arrive late and change as the pointer moves along the
//! taskbar — and reports each change to the event loop.

use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::{Interface, IUnknown, VARIANT};
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::{
    AccessibleChildren, AccessibleObjectFromPoint, AccessibleObjectFromWindow, IAccessible, ROLE_SYSTEM_LISTITEM,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, IsWindowVisible, OBJID_CLIENT};
use winit::event_loop::EventLoopProxy;

use crate::win::{self, Hwnd, Rect};
use crate::UserEvent;

pub const POPUP_CLASS: &str = "TaskListThumbnailWnd";
const POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    pub rect: Rect,
}

/// What the preview popup shows right now (`visible: false` = it's gone).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub popup: Hwnd,
    pub visible: bool,
    pub popup_rect: Rect,
    /// The whole card area (the MSAA list).
    pub list: Option<Rect>,
    pub cards: Vec<Card>,
    /// Name of the taskbar button under the pointer ("Telegram Desktop - 1
    /// running window"): which app the popup is for before its cards load.
    pub button: Option<String>,
}

pub struct Watcher {
    tx: Option<Sender<Hwnd>>,
    join: Option<JoinHandle<()>>,
}

impl Watcher {
    pub fn start(proxy: EventLoopProxy<UserEvent>) -> Self {
        let (tx, rx) = mpsc::channel::<Hwnd>();
        let join = std::thread::Builder::new()
            .name("aobs-previews".into())
            .spawn(move || run(rx, proxy))
            .ok();
        Self { tx: Some(tx), join }
    }

    /// The popup just appeared: start following it.
    pub fn watch(&self, popup: Hwnd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(popup);
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.tx = None; // the thread sees the channel close and exits
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn run(rx: Receiver<Hwnd>, proxy: EventLoopProxy<UserEvent>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    'idle: while let Ok(mut popup) = rx.recv() {
        let mut last: Option<Scan> = None;
        loop {
            let scan = read(popup);
            let gone = !scan.visible;
            if last.as_ref() != Some(&scan) {
                let _ = proxy.send_event(UserEvent::Previews(scan.clone()));
                last = Some(scan);
            }
            if gone {
                continue 'idle;
            }
            match rx.recv_timeout(POLL) {
                Ok(p) => popup = p,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break 'idle,
            }
        }
    }
    unsafe { CoUninitialize() };
}

fn read(popup: Hwnd) -> Scan {
    let visible = unsafe { IsWindowVisible(win::h(popup)).as_bool() };
    let mut scan = Scan {
        popup,
        visible,
        popup_rect: win::window_rect(popup).unwrap_or_default(),
        list: None,
        cards: Vec::new(),
        button: None,
    };
    if !visible {
        return scan;
    }
    if let Some(list) = popup_list(popup) {
        let me = VARIANT::from(0i32);
        scan.list = location(&list, &me);
        scan.cards = cards(&list);
    }
    scan.button = button_under_pointer();
    scan
}

fn popup_list(popup: Hwnd) -> Option<IAccessible> {
    let mut p: *mut c_void = std::ptr::null_mut();
    unsafe {
        AccessibleObjectFromWindow(win::h(popup), OBJID_CLIENT.0 as u32, &IAccessible::IID, &mut p).ok()?;
        (!p.is_null()).then(|| IAccessible::from_raw(p))
    }
}

fn location(acc: &IAccessible, child: &VARIANT) -> Option<Rect> {
    let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
    unsafe { acc.accLocation(&mut x, &mut y, &mut w, &mut h, child).ok()? };
    (w > 0 && h > 0).then_some(Rect { x, y, w, h })
}

fn role(acc: &IAccessible, child: &VARIANT) -> Option<u32> {
    let v = unsafe { acc.get_accRole(child).ok()? };
    i32::try_from(&v).ok().map(|r| r as u32)
}

fn name(acc: &IAccessible, child: &VARIANT) -> Option<String> {
    let s = unsafe { acc.get_accName(child).ok()? }.to_string();
    (!s.is_empty()).then_some(s)
}

/// A child VARIANT is either a full object (VT_DISPATCH) or a plain id.
fn as_object(v: &VARIANT) -> Option<IAccessible> {
    const VT_UNKNOWN: u16 = 13;
    const VT_DISPATCH: u16 = 9;
    unsafe {
        let raw = v.as_raw();
        let vt = raw.Anonymous.Anonymous.vt;
        if vt != VT_DISPATCH && vt != VT_UNKNOWN {
            return None;
        }
        let p = raw.Anonymous.Anonymous.Anonymous.punkVal;
        IUnknown::from_raw_borrowed(&p)?.cast::<IAccessible>().ok()
    }
}

fn cards(list: &IAccessible) -> Vec<Card> {
    let n = unsafe { list.accChildCount() }.unwrap_or(0);
    if n <= 0 || n > 64 {
        return Vec::new();
    }
    let mut kids = vec![VARIANT::default(); n as usize];
    let mut got = 0;
    if unsafe { AccessibleChildren(list, 0, &mut kids, &mut got) }.is_err() {
        return Vec::new();
    }
    let me = VARIANT::from(0i32);
    let mut out = Vec::new();
    for k in kids.iter().take(got.max(0) as usize) {
        let card = match as_object(k) {
            Some(obj) => (role(&obj, &me) == Some(ROLE_SYSTEM_LISTITEM))
                .then(|| Some(Card { title: name(&obj, &me)?, rect: location(&obj, &me)? }))
                .flatten(),
            None => (role(list, k) == Some(ROLE_SYSTEM_LISTITEM))
                .then(|| Some(Card { title: name(list, k)?, rect: location(list, k)? }))
                .flatten(),
        };
        out.extend(card);
    }
    out
}

fn button_under_pointer() -> Option<String> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt).ok()? };
    let root = win::root_at(pt.x, pt.y);
    if !matches!(win::class_name(root).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
        return None;
    }
    let mut acc: Option<IAccessible> = None;
    let mut child = VARIANT::default();
    unsafe { AccessibleObjectFromPoint(pt, &mut acc, &mut child).ok()? };
    name(acc.as_ref()?, &child)
}
