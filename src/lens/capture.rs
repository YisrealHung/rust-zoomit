//! Live capture of one monitor with Windows.Graphics.Capture.

use windows::core::{factory, Interface, Result};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

pub struct Capture {
    pub monitor: HMONITOR,
    device: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
}

impl Capture {
    pub fn new(device: &IDirect3DDevice, monitor: HMONITOR) -> Result<Self> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor)? };
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        // The real cursor sits exactly at the lens centre, so don't draw a second, magnified one.
        let _ = session.SetIsCursorCaptureEnabled(false);
        // No yellow capture border (Windows 11).
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;
        Ok(Self { monitor, device: device.clone(), pool, session, size })
    }

    /// Drains the frame pool and, if a new frame arrived, calls `use_frame` with its texture
    /// (valid only during the call; copy it) and the content size. Returns true if it did.
    pub fn latest(&mut self, use_frame: impl FnOnce(&ID3D11Texture2D, u32, u32)) -> bool {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(frame) {
                let _ = old.Close();
            }
        }
        let Some(frame) = newest else { return false };
        let Ok(content) = frame.ContentSize() else {
            let _ = frame.Close();
            return false;
        };
        let tex = frame
            .Surface()
            .ok()
            .and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>().ok())
            .and_then(|a| unsafe { a.GetInterface::<ID3D11Texture2D>().ok() });
        let used = if let Some(tex) = &tex {
            use_frame(tex, content.Width as u32, content.Height as u32);
            true
        } else {
            false
        };
        drop(tex);
        let _ = frame.Close();
        if content.Width != self.size.Width || content.Height != self.size.Height {
            // Resolution changed: rebuild the pool at the new size.
            self.size = content;
            let _ = self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, content);
        }
        used
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
