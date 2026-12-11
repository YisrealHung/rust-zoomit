//! Cursor-following live magnifier lens.
//!
//! A click-through, always-on-top window that is excluded from screen capture shows a magnified,
//! continuously updated copy of the area around the cursor.

mod capture;
mod render;

use crate::config::Config;
use crate::monitor::{cursor_pos, monitor_at};
use capture::Capture;
use render::{Params, Renderer};
use windows::core::{w, Interface, Result};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::Win32::UI::WindowsAndMessaging::*;

unsafe extern "system" fn lens_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn create_window(size: i32) -> Result<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(lens_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("rust_zoomit_lens"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_NOREDIRECTIONBITMAP,
            w!("rust_zoomit_lens"),
            w!("rust_zoomit lens"),
            WS_POPUP,
            0,
            0,
            size,
            size,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        // Layered + transparent = mouse input goes straight through to the app below.
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        // Keep ourselves out of the capture, otherwise the lens would magnify itself.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        Ok(hwnd)
    }
}

pub struct Lens {
    hwnd: HWND,
    renderer: Renderer,
    winrt_device: IDirect3DDevice,
    capture: Option<Capture>,
    visible: bool,
}

impl Lens {
    pub fn new(cfg: &Config) -> Result<Self> {
        let m = monitor_at(cursor_pos());
        let size = (cfg.lens.size as f32 * m.scale).round() as i32;
        let hwnd = create_window(size)?;
        let renderer = Renderer::new(hwnd, size as u32, size as u32)?;
        let winrt_device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&renderer.dxgi_device)? }.cast()?;
        Ok(Self { hwnd, renderer, winrt_device, capture: None, visible: false })
    }

    pub fn start(&mut self) -> Result<()> {
        let m = monitor_at(cursor_pos());
        self.renderer.clear_source();
        self.capture = Some(Capture::new(&self.winrt_device, m.handle)?);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.capture = None;
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }

    /// Renders one frame. Blocks until vsync (Present(1)), which paces the main loop.
    pub fn tick(&mut self, cfg: &Config, zoom: f32) {
        let p = cursor_pos();
        let m = monitor_at(p);

        // Cursor moved to another monitor: capture that one instead.
        if self.capture.as_ref().map(|c| c.monitor) != Some(m.handle) {
            self.capture = None;
            self.renderer.clear_source();
            match Capture::new(&self.winrt_device, m.handle) {
                Ok(c) => self.capture = Some(c),
                Err(_) => return,
            }
        }

        // Size follows the DPI of the monitor the cursor is on.
        let size = ((cfg.lens.size as f32 * m.scale).round() as u32).max(16);
        if self.renderer.resize(size, size).is_err() {
            return;
        }

        let renderer = &mut self.renderer;
        if let Some(cap) = self.capture.as_mut() {
            cap.latest(|tex, _, _| renderer.upload(tex));
        }
        let Some((tw, th)) = self.renderer.source_size() else {
            // Nothing captured yet: don't show an empty lens, but still pace the loop.
            unsafe {
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
            return;
        };
        let (tw, th) = (tw as f32, th as f32);
        let half = size as f32 / 2.0 / zoom;
        let params = Params {
            center: [(p.x - m.rect.left) as f32 / tw, (p.y - m.rect.top) as f32 / th],
            halfext: [half / tw, half / th],
            outsize: [size as f32, size as f32],
            srcmax: [m.width() as f32 / tw, m.height() as f32 / th],
            circle: if cfg.is_circle() { 1.0 } else { 0.0 },
            border: (3.0 * m.scale).round(),
            pad: [0.0; 2],
        };

        let x = p.x - size as i32 / 2;
        let y = p.y - size as i32 / 2;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                size as i32,
                size as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
            );
        }
        self.visible = true;
        if self.renderer.draw(&params, cfg.nearest_filter()).is_err() {
            unsafe {
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
        }
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        self.stop();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
