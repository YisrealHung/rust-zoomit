//! Full-screen live zoom through the Magnification API.
//! DWM does the scaling, so apps keep running and mouse clicks land where they appear.

use crate::monitor::{cursor_pos, monitor_at};
use windows::Win32::UI::Magnification::*;

pub struct FullZoom {
    active: bool,
}

impl FullZoom {
    pub fn new() -> Self {
        Self { active: false }
    }

    pub fn start(&mut self) -> bool {
        if !self.active {
            self.active = unsafe { MagInitialize().as_bool() };
        }
        self.active
    }

    /// Applies `zoom` around the cursor. The view tracks the cursor proportionally:
    /// the cursor stays at the same place on screen, so every part of the monitor is reachable
    /// and the view never jumps.
    pub fn update(&mut self, zoom: f32) {
        if !self.active {
            return;
        }
        let p = cursor_pos();
        let m = monitor_at(p);
        let k = 1.0 - 1.0 / zoom;
        let x = m.rect.left as f32 + (p.x - m.rect.left) as f32 * k;
        let y = m.rect.top as f32 + (p.y - m.rect.top) as f32 * k;
        unsafe {
            let _ = MagSetFullscreenTransform(zoom, x.round() as i32, y.round() as i32);
        }
    }

    pub fn stop(&mut self) {
        if self.active {
            unsafe {
                let _ = MagSetFullscreenTransform(1.0, 0, 0);
                let _ = MagUninitialize();
            }
            self.active = false;
        }
    }
}

impl Drop for FullZoom {
    fn drop(&mut self) {
        self.stop();
    }
}
