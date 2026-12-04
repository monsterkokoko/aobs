//! The low-level keyboard and mouse hooks live on their own thread.
//!
//! Windows calls an LL hook on the thread that installed it, and every key
//! press / mouse move in the whole system waits for that callback. On the UI
//! thread, any busy moment (a frame, a rescan, creating a device) made the
//! cursor stutter system-wide. This thread does nothing but pump messages, so
//! the hooks always answer at once.

use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_QUIT,
};
use winit::event_loop::EventLoopProxy;

use crate::{clickguard, shots, UserEvent};

pub struct LowLevelHooks {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl LowLevelHooks {
    pub fn start(proxy: EventLoopProxy<UserEvent>) -> Self {
        shots::set_proxy(proxy);
        let (tx, rx) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("aobs-ll-hooks".into())
            .spawn(move || unsafe {
                // Every key press and mouse move in the system waits for this
                // thread; if it answers late Windows skips the hook (a stray
                // system Alt+Tab grid, cursor stutter). Never let it queue.
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                let mut msg = MSG::default();
                // Make sure this thread has a message queue before anyone posts to it.
                let _ = PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE);
                let keyboard = shots::KeyboardHook::install();
                let mouse = clickguard::MouseHook::install();
                let _ = tx.send(GetCurrentThreadId());
                while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
                // Unhook on the thread that hooked.
                drop(keyboard);
                drop(mouse);
            })
            .ok();
        let thread_id = if join.is_some() { rx.recv().unwrap_or(0) } else { 0 };
        Self { thread_id, join }
    }
}

impl Drop for LowLevelHooks {
    fn drop(&mut self) {
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
