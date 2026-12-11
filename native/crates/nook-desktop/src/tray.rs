//! The icon in the notification area, as the Electron app has it: a red dot while something
//! waits for you and the count in its tooltip and menu, a click to bring the window back, and
//! Open Nook and Quit Nook on a right click. Close puts the window away here, so calls and
//! messages keep going, unless that is turned off.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use nook_core::store::store;

const KEY: &str = "nook.tray.v1";
/// The icon, at four times the smallest size: made smaller for the size Windows asks for.
#[cfg(windows)]
const PICTURE: &[u8] = include_bytes!("../../../../desktop/tray@4x.png");

/// Close keeps Nook running in the tray. On unless turned off.
pub fn keeps_in_tray() -> bool {
    store().get(KEY).as_deref() != Some("off")
}

pub fn set_keeps_in_tray(on: bool) {
    store().set(KEY, if on { "on" } else { "off" });
}

/// What the tray asks the app to do.
pub enum Event {
    Quit,
}

static EVENTS: once_cell::sync::Lazy<(async_channel::Sender<Event>, async_channel::Receiver<Event>)> = once_cell::sync::Lazy::new(async_channel::unbounded);

pub fn events() -> async_channel::Receiver<Event> {
    EVENTS.1.clone()
}

/// The app's window, and the tray's own hidden one.
static MAIN: AtomicIsize = AtomicIsize::new(0);
static TRAY: AtomicIsize = AtomicIsize::new(0);
static UNREAD: AtomicU32 = AtomicU32::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);

/// What waits, in words, as the Electron app says it.
pub fn unread_words(n: u32) -> String {
    match n {
        0 => String::new(),
        1 => "1 new notification".into(),
        n if n > 9999 => "9999+ new notifications".into(),
        n => format!("{n} new notifications"),
    }
}

/// True while the icon is up, so Close has somewhere to put the window.
pub fn running() -> bool {
    TRAY.load(Ordering::Relaxed) != 0
}

#[cfg(windows)]
fn hwnd_of(window: &gpui::Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Another Nook is running here: it is brought to the front, and this one should stop. Only in
/// a release build, so a build being worked on starts beside the one you use.
pub fn already_running() -> bool {
    #[cfg(all(windows, not(debug_assertions)))]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
        let class: Vec<u16> = "NookTray".encode_utf16().chain(std::iter::once(0)).collect();
        let other = FindWindowW(class.as_ptr(), std::ptr::null());
        if !other.is_null() {
            PostMessageW(other, win::SHOW, 0, 0);
            return true;
        }
    }
    false
}

/// Puts the icon up, once, for this window.
pub fn start(window: &gpui::Window) {
    #[cfg(windows)]
    {
        MAIN.store(hwnd_of(window), Ordering::Relaxed);
        if !STARTED.swap(true, Ordering::Relaxed) {
            std::thread::spawn(|| unsafe { win::run() });
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// How many things wait: the dot and the words follow it.
pub fn set_unread(n: u32) {
    if UNREAD.swap(n, Ordering::Relaxed) != n {
        #[cfg(windows)]
        unsafe {
            let tray = TRAY.load(Ordering::Relaxed);
            if tray != 0 {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(tray as _, win::REPAINT, 0, 0);
            }
        }
    }
}

/// Puts the window away; the icon brings it back.
pub fn hide(window: &gpui::Window) {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd_of(window) as _, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE);
    }
    #[cfg(not(windows))]
    window.minimize_window();
}

/// Shows the window again and puts it in front.
pub fn bring_back() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let main = MAIN.load(Ordering::Relaxed) as windows_sys::Win32::Foundation::HWND;
        if main.is_null() {
            return;
        }
        ShowWindow(main, if IsIconic(main) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(main);
    }
}

/// Takes the icon down, before quitting.
pub fn remove() {
    #[cfg(windows)]
    unsafe {
        let tray = TRAY.swap(0, Ordering::Relaxed);
        if tray != 0 {
            let mut data = win::data(tray as _);
            windows_sys::Win32::UI::Shell::Shell_NotifyIconW(windows_sys::Win32::UI::Shell::NIM_DELETE, &mut data);
        }
    }
}

#[cfg(windows)]
mod win {
    use std::sync::atomic::Ordering;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_MODIFY, NOTIFYICONDATAW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    use super::{bring_back, unread_words, Event, EVENTS, PICTURE, TRAY, UNREAD};

    const CLICKED: u32 = WM_APP + 1;
    pub const REPAINT: u32 = WM_APP + 2;
    /// A second start asks this one to show itself.
    pub const SHOW: u32 = WM_APP + 3;
    const OPEN: usize = 1;
    const QUIT: usize = 2;
    /// Nook's red for the dot.
    const RED: [u8; 3] = [0xc2, 0x2e, 0x48];
    static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static ICONS: std::sync::Mutex<(HICONS, HICONS)> = std::sync::Mutex::new((HICONS(0), HICONS(0)));

    #[derive(Clone, Copy)]
    struct HICONS(isize);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub unsafe fn data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = std::mem::zeroed();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data
    }

    /// The picture, at the size Windows shows tray icons, with the dot when something waits.
    fn picture(dot: bool) -> Option<Vec<u8>> {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as u32;
        let img = image::load_from_memory(PICTURE).ok()?.to_rgba8();
        let mut img = image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3);
        if dot {
            let s = size as f32;
            let r = (s * 0.36 / 2.0).max(2.5);
            let gap = (s * 0.07).max(1.0);
            let (cx, cy) = (s - r, r);
            let cover = |d: f32, radius: f32| (radius - d + 0.5).clamp(0.0, 1.0);
            for (x, y, px) in img.enumerate_pixels_mut() {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let clear = cover(d, r + gap);
                if clear <= 0.0 {
                    continue;
                }
                let a = px[3] as f32 / 255.0 * (1.0 - clear);
                let dot = cover(d, r);
                let out_a = dot + a * (1.0 - dot);
                for c in 0..3 {
                    let v = if out_a > 0.0 { (RED[c] as f32 * dot + px[c] as f32 * a * (1.0 - dot)) / out_a } else { 0.0 };
                    px[c] = v.round().clamp(0.0, 255.0) as u8;
                }
                px[3] = (out_a * 255.0).round() as u8;
            }
        }
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(png)
    }

    unsafe fn icon(dot: bool) -> HICON {
        let mut icons = ICONS.lock().unwrap();
        let slot = if dot { &mut icons.1 } else { &mut icons.0 };
        if slot.0 == 0 {
            if let Some(png) = picture(dot) {
                let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64);
                slot.0 = CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, size, size, LR_DEFAULTCOLOR) as isize;
            }
        }
        slot.0 as HICON
    }

    unsafe fn paint(hwnd: HWND, first: bool) {
        let n = UNREAD.load(Ordering::Relaxed);
        let mut data = data(hwnd);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = CLICKED;
        data.hIcon = icon(n > 0);
        let tip = if n > 0 { format!("Nook · {}", unread_words(n)) } else { "Nook".into() };
        for (i, c) in tip.encode_utf16().take(127).enumerate() {
            data.szTip[i] = c;
        }
        if data.hIcon.is_null() {
            log::warn!("tray: no icon picture");
        }
        if Shell_NotifyIconW(if first { NIM_ADD } else { NIM_MODIFY }, &mut data) == 0 {
            log::warn!("tray: the icon was not {}", if first { "put up" } else { "changed" });
        }
    }

    unsafe fn menu(hwnd: HWND) {
        let menu = CreatePopupMenu();
        let n = UNREAD.load(Ordering::Relaxed);
        if n > 0 {
            AppendMenuW(menu, MF_STRING, OPEN, wide(&unread_words(n)).as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        }
        AppendMenuW(menu, MF_STRING, OPEN, wide("Open Nook").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, QUIT, wide("Quit Nook").as_ptr());
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // So the menu goes away when you click elsewhere.
        SetForegroundWindow(hwnd);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, at.x, at.y, 0, hwnd, std::ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        match picked as usize {
            OPEN => bring_back(),
            QUIT => {
                let _ = EVENTS.0.try_send(Event::Quit);
            }
            _ => {}
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            CLICKED => {
                match (lparam as u32) & 0xffff {
                    WM_LBUTTONUP => bring_back(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
                    _ => {}
                }
                0
            }
            REPAINT => {
                paint(hwnd, false);
                0
            }
            SHOW => {
                bring_back();
                0
            }
            // Explorer started again: the icon has to be put back.
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                paint(hwnd, true);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub unsafe fn run() {
        let class = wide("NookTray");
        let instance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(proc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide("Nook tray").as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null());
        if hwnd.is_null() {
            log::warn!("tray: no window");
            return;
        }
        TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);
        TRAY.store(hwnd as isize, Ordering::Relaxed);
        paint(hwnd, true);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
