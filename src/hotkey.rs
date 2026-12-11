//! Global hotkeys (RegisterHotKey) and the modifier+wheel hook used while zoomed.

use crate::config::{parse_combo, KeyCombo};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const HK_LENS: i32 = 1;
pub const HK_FULL: i32 = 2;
pub const HK_IN: i32 = 3;
pub const HK_OUT: i32 = 4;
pub const HK_CLOSE: i32 = 5;

/// Posted to the main window by the wheel hook; wParam = wheel delta (i16).
pub const WM_APP_WHEEL: u32 = WM_APP + 2;

/// Registers one hotkey. Empty strings mean "disabled". Returns a readable error on failure.
pub fn register(hwnd: HWND, id: i32, name: &str, spec: &str, repeat: bool) -> Result<(), String> {
    unregister(hwnd, id);
    if spec.trim().is_empty() {
        return Ok(());
    }
    let c = parse_combo(spec).map_err(|e| format!("{name}：{e}"))?;
    let vk = c.vk.ok_or_else(|| format!("{name}：「{spec}」缺少按鍵"))?;
    let mut mods = c.modifiers();
    if !repeat {
        mods |= MOD_NOREPEAT;
    }
    unsafe { RegisterHotKey(Some(hwnd), id, mods, vk) }
        .map_err(|_| format!("{name}：「{spec}」已被其他程式使用"))
}

pub fn unregister(hwnd: HWND, id: i32) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), id);
    }
}

// ---- wheel hook -------------------------------------------------------------

static HOOK: AtomicIsize = AtomicIsize::new(0);
static TARGET: AtomicIsize = AtomicIsize::new(0);
/// bit0 ctrl, bit1 alt, bit2 shift, bit3 win; WHEEL_ANY = plain wheel; 0 = disabled
static WHEEL_MODS: AtomicU32 = AtomicU32::new(0);
/// Wheel zooms with no modifier needed (default).
pub const WHEEL_ANY: u32 = 0x100;

fn mods_bits(c: &KeyCombo) -> u32 {
    c.ctrl as u32 | (c.alt as u32) << 1 | (c.shift as u32) << 2 | (c.win as u32) << 3
}

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000 != 0 }
}

fn current_mods() -> u32 {
    let ctrl = down(VK_CONTROL);
    let alt = down(VK_MENU);
    let shift = down(VK_SHIFT);
    let win = down(VK_LWIN) || down(VK_RWIN);
    ctrl as u32 | (alt as u32) << 1 | (shift as u32) << 2 | (win as u32) << 3
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam.0 as u32 == WM_MOUSEWHEEL {
        let want = WHEEL_MODS.load(Ordering::Relaxed);
        if want == WHEEL_ANY || (want != 0 && current_mods() == want) {
            let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            let delta = (info.mouseData >> 16) as i16;
            let target = HWND(TARGET.load(Ordering::Relaxed) as *mut _);
            unsafe {
                let _ = PostMessageW(Some(target), WM_APP_WHEEL, WPARAM(delta as u16 as usize), LPARAM(0));
            }
            return LRESULT(1); // swallow it so the app underneath does not also scroll/zoom
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Parses the wheel modifier: "" = plain wheel, "off" = disabled, otherwise modifiers only.
pub fn parse_wheel_modifier(spec: &str) -> Result<u32, String> {
    let t = spec.trim();
    if t.is_empty() {
        return Ok(WHEEL_ANY);
    }
    if t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("none") {
        return Ok(0);
    }
    let c = parse_combo(spec).map_err(|e| format!("wheel_modifier：{e}"))?;
    if c.vk.is_some() {
        return Err(format!("wheel_modifier：「{spec}」只能填修飾鍵（Ctrl/Alt/Shift/Win）"));
    }
    Ok(mods_bits(&c))
}

pub fn install_wheel_hook(target: HWND, mods: u32) {
    if mods == 0 || HOOK.load(Ordering::Relaxed) != 0 {
        return;
    }
    WHEEL_MODS.store(mods, Ordering::Relaxed);
    TARGET.store(target.0 as isize, Ordering::Relaxed);
    if let Ok(h) = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) } {
        HOOK.store(h.0 as isize, Ordering::Relaxed);
    }
}

pub fn remove_wheel_hook() {
    let h = HOOK.swap(0, Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(h as *mut _));
        }
    }
}
