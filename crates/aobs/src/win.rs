//! Thin Win32 helpers. HWNDs travel as `isize` so they are Copy/Hash/Send.

use std::ffi::c_void;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, EnumWindows, FindWindowExW, GetAncestor,
    GetClassNameW, GetWindowTextW,
    GetForegroundWindow,
    GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, WindowFromPoint, GA_ROOT,
    GWL_EXSTYLE, GWL_STYLE, GW_HWNDNEXT, GW_HWNDPREV, GW_OWNER, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST,
    SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_HIDEWINDOW, SWP_SHOWWINDOW, SW_HIDE, WDA_EXCLUDEFROMCAPTURE, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};

pub type Hwnd = isize;

#[inline]
pub fn h(hwnd: Hwnd) -> HWND {
    HWND(hwnd as *mut c_void)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn from(r: RECT) -> Self {
        Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
    }
}

pub fn window_pid(hwnd: Hwnd) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h(hwnd), Some(&mut pid)) };
    pid
}

/// Lower-cased executable file name, e.g. `telegram.exe`.
pub fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(handle);
        r.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(path.rsplit(['\\', '/']).next().unwrap_or(&path).to_lowercase())
    }
}

pub fn is_window(hwnd: Hwnd) -> bool {
    unsafe { IsWindow(h(hwnd)).as_bool() }
}

/// Visible and not minimized.
pub fn is_on_screen(hwnd: Hwnd) -> bool {
    unsafe { IsWindowVisible(h(hwnd)).as_bool() && !IsIconic(h(hwnd)).as_bool() }
}

pub fn is_visible(hwnd: Hwnd) -> bool {
    unsafe { IsWindowVisible(h(hwnd)).as_bool() }
}

pub fn window_text(hwnd: Hwnd) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h(hwnd), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn window_rect(hwnd: Hwnd) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(h(hwnd), &mut r).ok()? };
    Some(Rect::from(r))
}

/// What the user actually sees of the window (no invisible resize borders).
pub fn visible_bounds(hwnd: Hwnd) -> Option<Rect> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            h(hwnd),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    let rect = if ok { Rect::from(r) } else { window_rect(hwnd)? };
    (rect.w > 0 && rect.h > 0).then_some(rect)
}

pub fn is_cloaked(hwnd: Hwnd) -> bool {
    let mut c: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(h(hwnd), DWMWA_CLOAKED, &mut c as *mut _ as *mut c_void, 4).is_ok() && c != 0
    }
}

pub fn class_name(hwnd: Hwnd) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h(hwnd), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Shell surfaces that must never be covered, whatever process owns them:
/// explorer.exe owns the desktop and the taskbar as well as folder windows,
/// and covering those means full-screen overlays redrawn all the time.
fn is_shell_surface(hwnd: Hwnd) -> bool {
    matches!(
        class_name(hwnd).as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "TaskListThumbnailWnd"
            // Transparent hover highlight Explorer creates over a taskbar
            // preview card each time the pointer reaches a button. Covering it
            // veiled every app's preview, late, and the mirror (a copy of an
            // empty window) let the user see the mist instead of the preview.
            | "TaskListOverlayWnd"
            | "TaskSwitcherWnd"
            | "MultitaskingViewFrame"
            | "XamlExplorerHostIslandWindow"
            | "ForegroundStaging"
            | "Shell_InputSwitchTopLevelWindow"
            | "Shell_LightDismissOverlay"
            | "ApplicationManager_DesktopShellWindow"
            | "EdgeUiInputTopWndClass"
            | "EdgeUiInputWndClass"
            | "SysShadow"
    )
}

/// An Open / Save As file dialog shown by any app (browser, editor, …).
/// It is an Explorer view living in the caller's process, so it is matched
/// by its window structure rather than by its exe.
pub fn is_file_dialog(hwnd: Hwnd) -> bool {
    if class_name(hwnd) != "#32770" {
        return false;
    }
    let has_child = |class: &str| {
        let wide: Vec<u16> = class.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { FindWindowExW(h(hwnd), HWND::default(), PCWSTR(wide.as_ptr()), PCWSTR::null()) }
            .is_ok_and(|w| !w.0.is_null())
    };
    // Vista+ common item dialog, or the legacy explorer-style one.
    has_child("DUIViewWndClassName") || has_child("SHELLDLL_DefView")
}

/// Telegram (Qt6 on Windows 10) draws its drop shadow as four separate
/// layered popups of class `WindowShadow`, owned by the main window. They
/// hold no content, but covering each one gave five cloaks fighting over
/// z-order on every drag step (owned windows must stay above their owner),
/// and the window visibly doubled while being moved.
fn is_shadow_decoration(hwnd: Hwnd) -> bool {
    let owned = unsafe { GetWindow(h(hwnd), GW_OWNER) }.is_ok_and(|o| !o.0.is_null());
    owned && class_name(hwnd) == "WindowShadow"
}

/// A visible, top-level, on-screen window worth covering.
pub fn is_coverable(hwnd: Hwnd) -> bool {
    let hw = h(hwnd);
    if is_shell_surface(hwnd) || is_shadow_decoration(hwnd) {
        return false;
    }
    unsafe {
        if !IsWindowVisible(hw).as_bool() || IsIconic(hw).as_bool() || GetAncestor(hw, GA_ROOT) != hw {
            return false;
        }
    }
    !is_cloaked(hwnd) && visible_bounds(hwnd).is_some_and(|r| r.w >= 4 && r.h >= 4)
}

pub fn dpi_scale(hwnd: Hwnd) -> f32 {
    let dpi = unsafe { GetDpiForWindow(h(hwnd)) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

pub fn top_level_windows() -> Vec<Hwnd> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<Hwnd>);
        v.push(hwnd.0 as isize);
        true.into()
    }
    let mut v: Vec<Hwnd> = Vec::with_capacity(256);
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

fn ex_style(hwnd: Hwnd) -> isize {
    unsafe { GetWindowLongPtrW(h(hwnd), GWL_EXSTYLE) }
}

/// A helper surface rather than a real window: context menus, tooltips,
/// dropdowns, little owned popups (e.g. a chat app's right-click menu).
/// They still get covered, but carry no notch / eye button.
pub fn is_auxiliary(hwnd: Hwnd) -> bool {
    if matches!(class_name(hwnd).as_str(), "#32768" | "tooltips_class32" | "ComboLBox" | "DropDown") {
        return true;
    }
    let ex = ex_style(hwnd);
    if ex & WS_EX_APPWINDOW.0 as isize != 0 {
        return false;
    }
    if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize != 0 {
        return true;
    }
    let st = unsafe { GetWindowLongPtrW(h(hwnd), GWL_STYLE) };
    let cap = WS_CAPTION.0 as isize;
    let framed = st & cap == cap || st & WS_THICKFRAME.0 as isize != 0;
    let owned = unsafe { GetWindow(h(hwnd), GW_OWNER) }.is_ok_and(|o| !o.0.is_null());
    owned && st & WS_POPUP.0 as isize != 0 && !framed
}

pub fn is_topmost(hwnd: Hwnd) -> bool {
    ex_style(hwnd) & WS_EX_TOPMOST.0 as isize != 0
}

/// Hide our own window from every screen capture (Windows 10 2004+).
pub fn exclude_from_capture(hwnd: Hwnd) -> bool {
    unsafe { SetWindowDisplayAffinity(h(hwnd), WDA_EXCLUDEFROMCAPTURE).is_ok() }
}

/// Move/resize several windows in one atomic step, so they never drift apart.
pub fn place_all(hwnds: &[Hwnd], r: Rect) {
    unsafe {
        let Ok(mut dwp) = BeginDeferWindowPos(hwnds.len() as i32) else { return };
        for &hw in hwnds {
            match DeferWindowPos(
                dwp,
                h(hw),
                HWND::default(),
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            ) {
                Ok(next) => dwp = next,
                Err(_) => return,
            }
        }
        let _ = EndDeferWindowPos(dwp);
    }
}

/// Show `mirror` then `veil` directly above `target`, at `r`, in ONE
/// window-manager transaction (separate calls each sync with the compositor
/// and cost ~10 ms together — too slow for a notification popping up).
/// `chain` is top to bottom: mirror, (under-mirror,) veil — all shown at
/// once, so a popup's veil is never seen through its transparent margins
/// before the under-mirror is up.
/// `on_top`: at the top of the topmost band instead (a hold: the target is
/// about to come to the front by itself).
pub fn stack_show(target: Hwnd, chain: &[Hwnd], r: Rect, on_top: bool) {
    let Some(&first) = chain.first() else { return };
    let target_top = is_topmost(target) || on_top;
    let mut above = if on_top { None } else { window_above(target) };
    while let Some(a) = above {
        if chain.contains(&a) {
            above = window_above(a);
        } else {
            break;
        }
    }
    preband_hidden(chain, target_top);
    let after = match above {
        Some(a) if is_topmost(a) == target_top => h(a),
        _ if target_top => HWND_TOPMOST,
        _ if is_topmost(first) => HWND_NOTOPMOST,
        _ => HWND_TOP,
    };
    let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
    unsafe {
        let Ok(mut dwp) = BeginDeferWindowPos(chain.len() as i32) else { return };
        let mut prev = after;
        for &w in chain {
            match DeferWindowPos(dwp, h(w), prev, r.x, r.y, r.w, r.h, flags) {
                Ok(next) => dwp = next,
                Err(_) => return,
            }
            prev = h(w);
        }
        let _ = EndDeferWindowPos(dwp);
    }
}

/// Put `chain[0]` right below `after` (None: top of its band — the topmost
/// band when `topmost`) and every next window directly below the previous one,
/// in ONE transaction. Moving them one by one let the compositor show a frame
/// in between with the veil above its mirror: the user saw a whole-window
/// (for a maximized app: whole-screen) flash of mist.
///
/// A batch does NOT move a window into the other band (topmost/normal) when
/// it is inserted after a window that switches band in the same batch —
/// measured: the veil stayed topmost above its freshly lowered mirror. So a
/// band change goes one window at a time, in an order where every step in
/// between is safe (mirror above veil, veil above the target):
///   up   — mirror first, then each next one right below the previous;
///   down — veil first, each inserted at the same anchor, so the next one
///          lands above the previous.
pub fn stack_chain(after: Option<Hwnd>, topmost: bool, chain: &[Hwnd]) {
    let Some(&first) = chain.first() else { return };
    let anchor = |w: Hwnd| match after {
        Some(a) => h(a),
        None if topmost => HWND_TOPMOST,
        None if is_topmost(w) => HWND_NOTOPMOST,
        None => HWND_TOP,
    };
    if chain.iter().all(|&w| is_topmost(w) == topmost) {
        unsafe {
            let Ok(mut dwp) = BeginDeferWindowPos(chain.len() as i32) else { return };
            let mut prev = anchor(first);
            for &w in chain {
                match DeferWindowPos(dwp, h(w), prev, 0, 0, 0, 0, ZFLAGS) {
                    Ok(next) => dwp = next,
                    Err(_) => return,
                }
                prev = h(w);
            }
            let _ = EndDeferWindowPos(dwp);
        }
        return;
    }
    unsafe {
        if topmost {
            let _ = SetWindowPos(h(first), anchor(first), 0, 0, 0, 0, ZFLAGS);
            for pair in chain.windows(2) {
                let _ = SetWindowPos(h(pair[1]), h(pair[0]), 0, 0, 0, 0, ZFLAGS);
            }
        } else {
            for &w in chain.iter().rev() {
                let _ = SetWindowPos(h(w), anchor(w), 0, 0, 0, 0, ZFLAGS);
            }
        }
    }
}

/// Before a batch that shows `chain` in the target's band: move the
/// still-hidden members into that band first (invisible, so no step can
/// flash) — the batch itself won't switch them (see `stack_chain`).
fn preband_hidden(chain: &[Hwnd], topmost: bool) {
    // Bottom first: each lands on top of its band, ending in chain order.
    for &w in chain.iter().rev() {
        if is_topmost(w) != topmost && !unsafe { IsWindowVisible(h(w)) }.as_bool() {
            set_topmost(w, topmost);
        }
    }
}

pub fn window_below(hwnd: Hwnd) -> Option<Hwnd> {
    unsafe { GetWindow(h(hwnd), GW_HWNDNEXT).ok().map(|w| w.0 as isize) }
}

pub fn window_above(hwnd: Hwnd) -> Option<Hwnd> {
    unsafe { GetWindow(h(hwnd), GW_HWNDPREV).ok().map(|w| w.0 as isize) }
}

/// `a` is somewhere above `b` in z-order.
pub fn is_above(a: Hwnd, b: Hwnd) -> bool {
    let mut cur = window_above(b);
    let mut steps = 0;
    while let Some(w) = cur {
        if w == a {
            return true;
        }
        steps += 1;
        if steps > 512 {
            break;
        }
        cur = window_above(w);
    }
    false
}

const ZFLAGS: SET_WINDOW_POS_FLAGS =
    SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOSIZE.0 | SWP_NOACTIVATE.0 | SWP_NOOWNERZORDER.0);

/// Top of the topmost band, or of the normal band.
pub fn place_top(hwnd: Hwnd, topmost: bool) {
    let after = if topmost { HWND_TOPMOST } else { HWND_TOP };
    unsafe {
        let _ = SetWindowPos(h(hwnd), after, 0, 0, 0, 0, ZFLAGS);
    }
}

pub fn set_topmost(hwnd: Hwnd, on: bool) {
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    unsafe {
        let _ = SetWindowPos(h(hwnd), after, 0, 0, 0, 0, ZFLAGS);
    }
}

pub fn foreground() -> Hwnd {
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn root_at(x: i32, y: i32) -> Hwnd {
    unsafe {
        let w = WindowFromPoint(POINT { x, y });
        GetAncestor(w, GA_ROOT).0 as isize
    }
}

/// Put `hwnd` directly below `above` in z-order.
pub fn place_below(hwnd: Hwnd, above: Hwnd) {
    unsafe {
        let _ = SetWindowPos(h(hwnd), h(above), 0, 0, 0, 0, ZFLAGS);
    }
}

pub fn is_iconic(hwnd: Hwnd) -> bool {
    unsafe { IsIconic(h(hwnd)).as_bool() }
}

/// Make `hwnd` the window in front, even from a background thread: it
/// shares the current foreground thread's input state for the moment (a
/// thread that isn't in front may not take the foreground on its own).
pub fn bring_forward(hwnd: Hwnd) {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetForegroundWindow, SetForegroundWindow, SwitchToThisWindow};
    let hw = h(hwnd);
    may_take_front();
    unsafe {
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = SetForegroundWindow(hw);
        let _ = BringWindowToTop(hw);
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        if GetForegroundWindow() != hw {
            SwitchToThisWindow(hw, true);
        }
    }
}

/// Let our process hand the front over: Windows allows it to the process
/// that sent the last input, so an empty mouse event (no move, no button)
/// goes first. Without it a window in front like Media Player kept it, and
/// the window we switched to only blinked on the taskbar.
fn may_take_front() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEINPUT};
    let input = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT::default() } };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

/// Switch to `hwnd` the way a taskbar button or Alt+Tab does (restoring it
/// if minimized), so a full-screen window on another monitor stays full
/// screen; the forced way only if that didn't take.
pub fn switch_to(hwnd: Hwnd) {
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos, ShowWindow, SwitchToThisWindow, SW_RESTORE};
    // A full-screen window that loses the front with the pointer still on
    // its monitor gives way to the taskbar there (the system takes it for
    // the user working on that screen): the pointer goes over to the
    // window's monitor for the switch, and comes back after.
    let mut back = None;
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            if let Some(to) = away_from_full_screen(pt, hwnd) {
                if SetCursorPos(to.x, to.y).is_ok() {
                    back = Some(pt);
                }
            }
        }
        may_take_front();
        SwitchToThisWindow(h(hwnd), true);
    }
    let mut done = false;
    for _ in 0..10 {
        if foreground() == hwnd && !is_iconic(hwnd) {
            done = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    if !done {
        if is_iconic(hwnd) {
            unsafe {
                let _ = ShowWindow(h(hwnd), SW_RESTORE);
            }
        }
        bring_forward(hwnd);
    }
    if let Some(pt) = back {
        // The full-screen window decides as it loses the front; give it
        // the moment.
        std::thread::sleep(std::time::Duration::from_millis(200));
        unsafe {
            let _ = SetCursorPos(pt.x, pt.y);
        }
    }
}

/// Where to put the pointer for switching to `to`: the middle of `to`'s
/// monitor, when the pointer is now on another monitor that the window in
/// front fills whole. None otherwise.
fn away_from_full_screen(pt: POINT, to: Hwnd) -> Option<POINT> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let fg = foreground();
    if fg == 0 || fg == to || window_pid(fg) == window_pid(to) {
        return None;
    }
    unsafe {
        let here = MonitorFromPoint(pt, MONITOR_DEFAULTTONULL);
        let there = MonitorFromWindow(h(to), MONITOR_DEFAULTTONEAREST);
        if here.is_invalid() || here == there || MonitorFromWindow(h(fg), MONITOR_DEFAULTTONULL) != here {
            return None;
        }
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if !GetMonitorInfoW(here, &mut mi).as_bool() || GetWindowRect(h(fg), &mut r).is_err() {
            return None;
        }
        let m = mi.rcMonitor;
        if r.left > m.left || r.top > m.top || r.right < m.right || r.bottom < m.bottom {
            return None;
        }
        let mut ti = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(there, &mut ti).as_bool() {
            return None;
        }
        let w = ti.rcWork;
        Some(POINT { x: (w.left + w.right) / 2, y: (w.top + w.bottom) / 2 })
    }
}

#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(ms: u32) -> u32;
    fn timeEndPeriod(ms: u32) -> u32;
}

/// 1 ms system timer resolution on/off (calls must pair up).
pub fn fine_timer(on: bool) {
    unsafe {
        if on {
            timeBeginPeriod(1);
        } else {
            timeEndPeriod(1);
        }
    }
}

/// Hide several windows in one transaction (one by one, the mirror went
/// first and the veil under it showed for a frame).
pub fn hide_all(hwnds: &[Hwnd]) {
    unsafe {
        let Ok(mut dwp) = BeginDeferWindowPos(hwnds.len() as i32) else { return };
        for &w in hwnds {
            match DeferWindowPos(
                dwp,
                h(w),
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_HIDEWINDOW,
            ) {
                Ok(next) => dwp = next,
                Err(_) => {
                    for &w in hwnds {
                        hide(w);
                    }
                    return;
                }
            }
        }
        let _ = EndDeferWindowPos(dwp);
    }
}

/// Show several windows (z-order untouched) in one transaction.
pub fn show_all(hwnds: &[Hwnd]) {
    unsafe {
        let Ok(mut dwp) = BeginDeferWindowPos(hwnds.len() as i32) else { return };
        for &w in hwnds {
            match DeferWindowPos(
                dwp,
                h(w),
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            ) {
                Ok(next) => dwp = next,
                Err(_) => return,
            }
        }
        let _ = EndDeferWindowPos(dwp);
    }
}

pub fn hide(hwnd: Hwnd) {
    unsafe {
        let _ = ShowWindow(h(hwnd), SW_HIDE);
    }
}

/// A live DWM thumbnail (the Alt-Tab preview mechanism) of one window, drawn
/// inside another of ours at 1:1.
pub struct Thumbnail(isize);

impl Thumbnail {
    pub fn register(dest: Hwnd, src: Hwnd) -> Option<Self> {
        unsafe { DwmRegisterThumbnail(h(dest), h(src)).ok().map(Thumbnail) }
    }

    /// `src_offset`: where the visible part starts inside the source window rect.
    pub fn update(&self, src_offset: (i32, i32), size: (i32, i32)) {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT { left: 0, top: 0, right: size.0, bottom: size.1 },
            rcSource: RECT {
                left: src_offset.0,
                top: src_offset.1,
                right: src_offset.0 + size.0,
                bottom: src_offset.1 + size.1,
            },
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
        };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(self.0, &props);
        }
    }
}

impl Thumbnail {
    /// Arbitrary rects (left, top, right, bottom): `src` inside the source
    /// window rect, `dest` inside the destination window.
    pub fn update_rects(&self, src: (i32, i32, i32, i32), dest: (i32, i32, i32, i32)) {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT { left: dest.0, top: dest.1, right: dest.2, bottom: dest.3 },
            rcSource: RECT { left: src.0, top: src.1, right: src.2, bottom: src.3 },
            opacity: 255,
            fVisible: (dest.2 > dest.0 && dest.3 > dest.1).into(),
            fSourceClientAreaOnly: false.into(),
        };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(self.0, &props);
        }
    }
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}
