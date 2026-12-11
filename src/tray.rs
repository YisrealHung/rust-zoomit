//! System tray icon: a procedurally drawn magnifier, right-click menu, balloon notices.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const TRAY_ID: u32 = 1;

pub const CMD_LENS: usize = 101;
pub const CMD_FULL: usize = 102;
pub const CMD_OPEN_CONFIG: usize = 103;
pub const CMD_RELOAD: usize = 104;
pub const CMD_EXIT: usize = 105;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_into(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

/// Draws a 32x32 magnifier icon (ring + handle) into an HICON.
pub fn make_icon() -> HICON {
    const N: i32 = 32;
    let mut px = vec![0u32; (N * N) as usize];
    let (cx, cy, r) = (13.0f32, 13.0f32, 9.0f32);
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            // ring
            let ring = (1.0 - ((d - r).abs() - 1.6).clamp(0.0, 1.0)).max(0.0);
            // glass tint
            let glass = if d < r - 1.0 { 0.35 } else { 0.0 };
            // handle: thick segment from (20,20) to (29,29)
            let t = (((fx - 20.0) + (fy - 20.0)) / 2.0).clamp(0.0, 9.0);
            let (hx, hy) = (20.0 + t, 20.0 + t);
            let hd = ((fx - hx).powi(2) + (fy - hy).powi(2)).sqrt();
            let handle = (1.0 - (hd - 2.2).clamp(0.0, 1.0)).max(0.0);
            let solid = ring.max(handle);
            let (a, c) = if solid > 0.0 {
                (solid, [0x20u32, 0x20, 0x20])
            } else if glass > 0.0 {
                (glass, [0x4Cu32, 0xA8, 0xFF])
            } else {
                (0.0, [0, 0, 0])
            };
            let a8 = (a * 255.0) as u32;
            // premultiplied BGRA
            let p = |v: u32| v * a8 / 255;
            px[(y * N + x) as usize] = a8 << 24 | p(c[0]) << 16 | p(c[1]) << 8 | p(c[2]);
        }
    }
    unsafe {
        let color = CreateBitmap(N, N, 1, 32, Some(px.as_ptr() as *const _));
        let mask = CreateBitmap(N, N, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

fn base_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        ..Default::default()
    }
}

pub fn add(hwnd: HWND, icon: HICON) {
    let mut d = base_data(hwnd);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_APP_TRAY;
    d.hIcon = icon;
    copy_into(&mut d.szTip, "rust_zoomit 即時放大");
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
    }
}

pub fn remove(hwnd: HWND) {
    let d = base_data(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &d);
    }
}

pub fn notify(hwnd: HWND, title: &str, text: &str) {
    let mut d = base_data(hwnd);
    d.uFlags = NIF_INFO;
    d.dwInfoFlags = NIIF_WARNING;
    copy_into(&mut d.szInfoTitle, title);
    copy_into(&mut d.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

pub struct MenuState<'a> {
    pub lens_on: bool,
    pub full_on: bool,
    pub lens_key: &'a str,
    pub full_key: &'a str,
}

pub fn show_menu(hwnd: HWND, s: &MenuState) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let label = |name: &str, key: &str| {
            if key.trim().is_empty() { wide(name) } else { wide(&format!("{name}\t{key}")) }
        };
        let lens = label("放大鏡", s.lens_key);
        let full = label("全螢幕放大", s.full_key);
        let open = wide("開啟設定檔");
        let reload = wide("重新載入設定");
        let exit = wide("結束");
        let chk = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | chk(s.lens_on), CMD_LENS, PCWSTR(lens.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING | chk(s.full_on), CMD_FULL, PCWSTR(full.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CONFIG, PCWSTR(open.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, CMD_RELOAD, PCWSTR(reload.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit.as_ptr()));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Required so the menu closes when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, Some(0), hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, Default::default(), Default::default());
        let _ = DestroyMenu(menu);
    }
}
