#![windows_subsystem = "windows"]
//! rust_zoomit: live (non-freezing) screen magnifier for Windows.
//! Two modes: a cursor-following lens and full-screen zoom. All hotkeys are configurable.

mod config;
mod fullzoom;
mod hotkey;
mod lens;
mod monitor;
mod tray;

use config::Config;
use fullzoom::FullZoom;
use lens::Lens;
use std::cell::RefCell;
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_SINGLETHREADED};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Off,
    Lens,
    Full,
}

struct App {
    hwnd: HWND,
    cfg: Config,
    wheel_mods: u32,
    mode: Mode,
    lens: Option<Lens>,
    full: FullZoom,
    zoom: f32,
    target: f32,
    last: Instant,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}
static mut TASKBAR_CREATED: u32 = 0;

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

impl App {
    /// (Re)registers the always-on toggle hotkeys; returns error lines.
    fn register_toggles(&mut self) -> Vec<String> {
        let h = &self.cfg.hotkeys;
        let mut errs = Vec::new();
        for (id, name, spec) in [
            (hotkey::HK_LENS, "toggle_lens", h.toggle_lens.clone()),
            (hotkey::HK_FULL, "toggle_fullscreen", h.toggle_fullscreen.clone()),
        ] {
            if let Err(e) = hotkey::register(self.hwnd, id, name, &spec, false) {
                errs.push(e);
            }
        }
        match hotkey::parse_wheel_modifier(&h.wheel_modifier) {
            Ok(m) => self.wheel_mods = m,
            Err(e) => {
                self.wheel_mods = 0;
                errs.push(e);
            }
        }
        errs
    }

    /// Hotkeys that only exist while zoomed (so Esc etc. are not stolen the rest of the time).
    fn register_active_keys(&mut self) {
        let h = self.cfg.hotkeys.clone();
        let mut errs = Vec::new();
        for (id, name, spec, repeat) in [
            (hotkey::HK_IN, "zoom_in", &h.zoom_in, true),
            (hotkey::HK_OUT, "zoom_out", &h.zoom_out, true),
            (hotkey::HK_CLOSE, "close", &h.close, false),
        ] {
            if let Err(e) = hotkey::register(self.hwnd, id, name, spec, repeat) {
                errs.push(e);
            }
        }
        hotkey::install_wheel_hook(self.hwnd, self.wheel_mods);
        if !errs.is_empty() {
            tray::notify(self.hwnd, "部分快速鍵無法使用", &errs.join("\n"));
        }
    }

    fn unregister_active_keys(&mut self) {
        for id in [hotkey::HK_IN, hotkey::HK_OUT, hotkey::HK_CLOSE] {
            hotkey::unregister(self.hwnd, id);
        }
        hotkey::remove_wheel_hook();
    }

    fn set_mode(&mut self, mode: Mode) {
        if mode == self.mode {
            return;
        }
        // Leave the current mode.
        match self.mode {
            Mode::Lens => {
                if let Some(l) = self.lens.as_mut() {
                    l.stop();
                }
            }
            Mode::Full => self.full.stop(),
            Mode::Off => {}
        }
        if mode == Mode::Off {
            self.unregister_active_keys();
            self.mode = Mode::Off;
            return;
        }
        // Enter the new one.
        let ok = match mode {
            Mode::Lens => self.start_lens(),
            Mode::Full => {
                let ok = self.full.start();
                if !ok {
                    tray::notify(self.hwnd, "無法啟動全螢幕放大", "Magnification API 初始化失敗。");
                }
                ok
            }
            Mode::Off => unreachable!(),
        };
        if !ok {
            if self.mode != Mode::Off {
                self.unregister_active_keys();
            }
            self.mode = Mode::Off;
            return;
        }
        if self.mode == Mode::Off {
            self.register_active_keys();
        }
        self.mode = mode;
        self.zoom = if self.cfg.zoom.smooth { 1.0 } else { self.target };
        self.last = Instant::now();
    }

    fn start_lens(&mut self) -> bool {
        if self.lens.is_none() {
            match Lens::new(&self.cfg) {
                Ok(l) => self.lens = Some(l),
                Err(e) => {
                    log(&format!("Lens::new failed: {e:?}"));
                    tray::notify(self.hwnd, "無法啟動放大鏡", &e.message());
                    return false;
                }
            }
        }
        if let Err(e) = self.lens.as_mut().unwrap().start() {
            log(&format!("Lens::start failed: {e:?}"));
            tray::notify(self.hwnd, "無法擷取螢幕", &e.message());
            return false;
        }
        true
    }

    fn toggle(&mut self, mode: Mode) {
        self.set_mode(if self.mode == mode { Mode::Off } else { mode });
    }

    fn change_zoom(&mut self, steps: f32) {
        if self.mode == Mode::Off {
            return;
        }
        let z = &self.cfg.zoom;
        self.target = (self.target + steps * z.step).clamp(z.min, z.max);
        if !z.smooth {
            self.zoom = self.target;
        }
    }

    /// One frame of whatever mode is active. Paced by vsync.
    fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.1);
        self.last = now;
        if self.cfg.zoom.smooth {
            let k = 1.0 - (-dt * 14.0).exp();
            self.zoom += (self.target - self.zoom) * k;
            if (self.target - self.zoom).abs() < 0.002 {
                self.zoom = self.target;
            }
        } else {
            self.zoom = self.target;
        }
        match self.mode {
            Mode::Lens => {
                if let Some(l) = self.lens.as_mut() {
                    l.tick(&self.cfg, self.zoom);
                }
            }
            Mode::Full => {
                self.full.update(self.zoom);
                unsafe {
                    let _ = DwmFlush();
                }
            }
            Mode::Off => {}
        }
    }

    fn reload(&mut self) {
        let was = self.mode;
        self.set_mode(Mode::Off);
        let (cfg, err) = config::load();
        self.cfg = cfg;
        self.target = self.cfg.zoom.default;
        self.lens = None; // rebuilt with the new size/shape on next use
        let mut errs = self.register_toggles();
        if let Some(e) = err {
            errs.insert(0, e);
        }
        if errs.is_empty() {
            tray::notify(self.hwnd, "rust_zoomit", "設定已重新載入。");
        } else {
            tray::notify(self.hwnd, "設定有問題", &errs.join("\n"));
        }
        if was != Mode::Off {
            self.set_mode(was);
        }
    }

    fn menu(&self) -> (bool, bool, String, String) {
        (
            self.mode == Mode::Lens,
            self.mode == Mode::Full,
            self.cfg.hotkeys.toggle_lens.clone(),
            self.cfg.hotkeys.toggle_fullscreen.clone(),
        )
    }
}

/// Appends a line to rust_zoomit.log next to the config file (errors only).
pub fn log(msg: &str) {
    use std::io::Write;
    let path = config::config_path().with_file_name("rust_zoomit.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{msg}");
    }
}

fn open_config() {
    let path = config::config_path();
    let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    unsafe {
        ShellExecuteW(None, w!("open"), w!("notepad.exe"), PCWSTR(wide.as_ptr()), None, SW_SHOWNORMAL);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            with_app(|a| match wp.0 as i32 {
                hotkey::HK_LENS => a.toggle(Mode::Lens),
                hotkey::HK_FULL => a.toggle(Mode::Full),
                hotkey::HK_IN => a.change_zoom(1.0),
                hotkey::HK_OUT => a.change_zoom(-1.0),
                hotkey::HK_CLOSE => a.set_mode(Mode::Off),
                _ => {}
            });
            LRESULT(0)
        }
        hotkey::WM_APP_WHEEL => {
            let delta = wp.0 as u16 as i16 as f32 / 120.0;
            with_app(|a| a.change_zoom(delta));
            LRESULT(0)
        }
        tray::WM_APP_TRAY => {
            let event = (lp.0 as u32) & 0xFFFF;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                // Don't hold the app borrow while the menu's modal loop runs.
                if let Some((lens_on, full_on, lk, fk)) = with_app(|a| a.menu()) {
                    tray::show_menu(
                        hwnd,
                        &tray::MenuState { lens_on, full_on, lens_key: &lk, full_key: &fk },
                    );
                }
            } else if event == WM_LBUTTONDBLCLK {
                with_app(|a| a.toggle(Mode::Lens));
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xFFFF {
                tray::CMD_LENS => {
                    with_app(|a| a.toggle(Mode::Lens));
                }
                tray::CMD_FULL => {
                    with_app(|a| a.toggle(Mode::Full));
                }
                tray::CMD_OPEN_CONFIG => open_config(),
                tray::CMD_RELOAD => {
                    with_app(|a| a.reload());
                }
                tray::CMD_EXIT => unsafe {
                    let _ = DestroyWindow(hwnd);
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            with_app(|a| a.set_mode(Mode::Off));
            tray::remove(hwnd);
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        m if m != 0 && m == unsafe { TASKBAR_CREATED } => {
            // Explorer restarted: put the tray icon back.
            tray::add(hwnd, tray::make_icon());
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn main() -> windows::core::Result<()> {
    unsafe {
        // Single instance.
        let _mutex = CreateMutexW(None, true, w!("Local\\rust_zoomit_single_instance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        RoInitialize(RO_INIT_SINGLETHREADED)?;

        let hinst = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("rust_zoomit_main"),
            hbrBackground: HBRUSH::default(),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("rust_zoomit_main"),
            w!("rust_zoomit"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        TASKBAR_CREATED = RegisterWindowMessageW(w!("TaskbarCreated"));

        let (cfg, err) = config::load();
        let mut app = App {
            hwnd,
            target: cfg.zoom.default,
            zoom: cfg.zoom.default,
            cfg,
            wheel_mods: 0,
            mode: Mode::Off,
            lens: None,
            full: FullZoom::new(),
            last: Instant::now(),
        };
        tray::add(hwnd, tray::make_icon());
        let mut errs = app.register_toggles();
        if let Some(e) = err {
            errs.insert(0, e);
        }
        if errs.is_empty() {
            let h = &app.cfg.hotkeys;
            tray::notify(
                hwnd,
                "rust_zoomit 已啟動",
                &format!(
                    "放大鏡：{}\n全螢幕：{}\n放大中{}滾動滾輪可調整倍率",
                    h.toggle_lens,
                    h.toggle_fullscreen,
                    if h.wheel_modifier.trim().is_empty() { "直接".to_string() } else { format!("按住 {} 並", h.wheel_modifier) }
                ),
            );
        } else {
            log(&errs.join("\n"));
            tray::notify(hwnd, "設定有問題", &errs.join("\n"));
        }
        APP.with(|a| *a.borrow_mut() = Some(app));

        // Message loop: block while idle, run per-frame while zoomed.
        let mut msg = MSG::default();
        loop {
            let active = with_app(|a| a.mode != Mode::Off).unwrap_or(false);
            if active {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return finish();
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                with_app(|a| a.tick());
            } else {
                let r = GetMessageW(&mut msg, None, 0, 0);
                if r.0 <= 0 {
                    return finish();
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

fn finish() -> windows::core::Result<()> {
    APP.with(|a| {
        if let Some(mut app) = a.borrow_mut().take() {
            app.set_mode(Mode::Off);
        }
    });
    Ok(())
}
