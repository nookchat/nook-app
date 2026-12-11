//! What there is to share: each screen and each open window, with a small picture of it, so the
//! app can offer them itself instead of Windows' own picker.

use std::sync::Arc;

use crate::screen::Picture;

/// One thing to share. The handles are Windows' own, kept as numbers so they cross threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Screen(isize),
    Window(isize),
}

/// One thing to share, as the picker shows it.
#[derive(Clone)]
pub struct Choice {
    pub target: Target,
    /// "Screen 1", or the window's title.
    pub name: String,
    /// "2560x1440 · main", or the app the window belongs to.
    pub detail: String,
    /// None for a minimized window, which has nothing to show.
    pub thumb: Option<Picture>,
}

/// The widest a small picture is.
pub const THUMB_WIDTH: i32 = 384;

/// The size of a small picture of something w by h, keeping its shape.
pub fn thumb_size(w: i32, h: i32) -> (i32, i32) {
    if w <= 0 || h <= 0 {
        return (0, 0);
    }
    let tw = w.min(THUMB_WIDTH);
    let th = ((h as i64 * tw as i64) / w as i64).max(1) as i32;
    (tw, th)
}

/// Every screen, then every window worth sharing, but not this app's own.
#[cfg(windows)]
pub fn list() -> Vec<Choice> {
    let mut out = Vec::new();
    out.extend(win::screens());
    out.extend(win::windows(std::process::id()));
    out
}

#[cfg(not(windows))]
pub fn list() -> Vec<Choice> {
    Vec::new()
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE, HBITMAP, HDC, HMONITOR, MONITORINFO, SRCCOPY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic};
    use windows_capture::monitor::Monitor;
    use windows_capture::window::Window;

    /// Draws into windows that use the graphics card too, which a plain copy leaves black.
    const PW_RENDERFULLCONTENT: u32 = 2;

    pub fn screens() -> Vec<Choice> {
        let primary = Monitor::primary().ok().map(|m| m.as_raw_hmonitor() as isize);
        let Ok(all) = Monitor::enumerate() else { return Vec::new() };
        all.into_iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let handle = m.as_raw_hmonitor() as isize;
                let rect = monitor_rect(handle)?;
                let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
                let main = primary == Some(handle);
                Some(Choice {
                    target: Target::Screen(handle),
                    name: format!("Screen {}", i + 1),
                    detail: if main { format!("{w}x{h} · main") } else { format!("{w}x{h}") },
                    thumb: grab_screen(&rect),
                })
            })
            .collect()
    }

    pub fn windows(own_pid: u32) -> Vec<Choice> {
        let Ok(all) = Window::enumerate() else { return Vec::new() };
        all.into_iter()
            .filter_map(|w| {
                let hwnd = HWND(w.as_raw_hwnd());
                let title = w.title().ok()?.trim().to_string();
                if title.is_empty() || title == "Program Manager" || cloaked(hwnd) {
                    return None;
                }
                if w.process_id().ok() == Some(own_pid) {
                    return None;
                }
                let app = w.process_name().ok().map(|n| n.trim_end_matches(".exe").trim_end_matches(".EXE").to_string()).unwrap_or_default();
                let minimized = unsafe { IsIconic(hwnd).as_bool() };
                Some(Choice {
                    target: Target::Window(w.as_raw_hwnd() as isize),
                    name: title,
                    detail: if minimized { format!("{app} · minimized") } else { app },
                    thumb: if minimized { None } else { grab_window(hwnd) },
                })
            })
            .collect()
    }

    /// Windows that are there but not shown, like apps waiting in the background.
    fn cloaked(hwnd: HWND) -> bool {
        let mut value: u32 = 0;
        let ok = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut value as *mut u32 as *mut _, std::mem::size_of::<u32>() as u32) };
        ok.is_ok() && value != 0
    }

    fn monitor_rect(handle: isize) -> Option<RECT> {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let ok = unsafe { GetMonitorInfoW(HMONITOR(handle as _), &mut info) };
        ok.as_bool().then_some(info.rcMonitor)
    }

    /// A small copy of part of the desktop.
    fn grab_screen(rect: &RECT) -> Option<Picture> {
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        let (tw, th) = thumb_size(w, h);
        if tw == 0 {
            return None;
        }
        unsafe {
            let screen = GetDC(None);
            let picture = shrink_from(screen, rect.left, rect.top, w, h, tw, th);
            ReleaseDC(None, screen);
            picture
        }
    }

    /// A small picture of one window, drawn by the window itself, so it shows even when covered.
    fn grab_window(hwnd: HWND) -> Option<Picture> {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect).ok()? };
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        if w < 8 || h < 8 || w > 16384 || h > 16384 {
            return None;
        }
        let (tw, th) = thumb_size(w, h);
        unsafe {
            let screen = GetDC(None);
            let full_dc = CreateCompatibleDC(Some(screen));
            let full = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(full_dc, full.into());
            let drawn = PrintWindow(hwnd, full_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
            let picture = if drawn { shrink_from(full_dc, 0, 0, w, h, tw, th) } else { None };
            SelectObject(full_dc, old);
            let _ = DeleteObject(full.into());
            let _ = DeleteDC(full_dc);
            ReleaseDC(None, screen);
            picture
        }
    }

    /// Copies w by h at (x, y) from a drawing into a new tw by th picture, smoothed.
    unsafe fn shrink_from(source: HDC, x: i32, y: i32, w: i32, h: i32, tw: i32, th: i32) -> Option<Picture> {
        let dc = CreateCompatibleDC(Some(source));
        let bitmap = CreateCompatibleBitmap(source, tw, th);
        let old = SelectObject(dc, bitmap.into());
        SetStretchBltMode(dc, HALFTONE);
        let _ = SetBrushOrgEx(dc, 0, 0, None);
        let copied = StretchBlt(dc, 0, 0, tw, th, Some(source), x, y, w, h, SRCCOPY).as_bool();
        SelectObject(dc, old);
        let picture = if copied { read(dc, bitmap, tw, th) } else { None };
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        picture
    }

    unsafe fn read(dc: HDC, bitmap: HBITMAP, w: i32, h: i32) -> Option<Picture> {
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Upside up: the first row is the top.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let rows = GetDIBits(dc, bitmap, 0, h as u32, Some(bgra.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        if rows == 0 {
            return None;
        }
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Some(Picture { width: w as u32, height: h as u32, bgra: Arc::new(bgra), seq: crate::screen::next_seq() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_picture_keeps_its_shape() {
        assert_eq!(thumb_size(2560, 1440), (384, 216));
        assert_eq!(thumb_size(200, 100), (200, 100));
        assert_eq!(thumb_size(0, 100), (0, 0));
    }
}
