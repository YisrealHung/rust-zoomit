//! D3D11 + DirectComposition renderer for the lens window.

use windows::core::{s, Interface, Result};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

const SHADER: &str = r#"
cbuffer P : register(b0) {
    float2 center;   // source centre, texture uv
    float2 halfext;  // half size of the sampled area, texture uv
    float2 outsize;  // lens size, pixels
    float2 srcmax;   // valid content extent, texture uv
    float  circle;   // 1 = circle, 0 = rounded rect
    float  border;   // border width, pixels
    float2 pad;
};
Texture2D tex : register(t0);
SamplerState smp : register(s0);

struct VO { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

VO vs(uint id : SV_VertexID) {
    VO o;
    float2 t = float2((id << 1) & 2, id & 2);
    o.uv = t;
    o.pos = float4(t * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

float4 ps(VO i) : SV_Target {
    float2 src = center + (i.uv - 0.5) * 2.0 * halfext;
    float3 c = tex.Sample(smp, src).rgb;
    if (any(src < 0) || any(src > srcmax)) c = float3(0.08, 0.08, 0.08);

    float2 q = (i.uv - 0.5) * outsize;
    float2 h = outsize * 0.5;
    float sdf;
    if (circle > 0.5) {
        sdf = length(q) - min(h.x, h.y);
    } else {
        float rr = min(14.0, min(h.x, h.y));
        float2 d = abs(q) - (h - rr);
        sdf = length(max(d, 0)) + min(max(d.x, d.y), 0) - rr;
    }
    float alpha = saturate(0.5 - sdf);
    float outer = saturate(sdf + border + 0.5);          // in the border band
    float inner = saturate(sdf + border * 0.45 + 0.5);   // outer half of the band
    float3 ring = lerp(float3(0.30, 0.62, 1.0), float3(0.06, 0.18, 0.40), inner);
    c = lerp(c, ring, outer);
    return float4(c * alpha, alpha);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Params {
    pub center: [f32; 2],
    pub halfext: [f32; 2],
    pub outsize: [f32; 2],
    pub srcmax: [f32; 2],
    pub circle: f32,
    pub border: f32,
    pub pad: [f32; 2],
}

pub struct Renderer {
    pub device: ID3D11Device,
    pub dxgi_device: IDXGIDevice,
    ctx: ID3D11DeviceContext,
    swapchain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    linear: ID3D11SamplerState,
    point: ID3D11SamplerState,
    src: Option<(ID3D11Texture2D, ID3D11ShaderResourceView, u32, u32)>,
    pub width: u32,
    pub height: u32,
    _dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
}

fn compile(entry: windows::core::PCSTR, target: windows::core::PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    let mut errors = None;
    let r = unsafe {
        D3DCompile(
            SHADER.as_ptr() as *const _,
            SHADER.len(),
            s!("lens.hlsl"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = r {
        if let Some(err) = errors {
            let msg = unsafe {
                std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize())
            };
            eprintln!("{}", String::from_utf8_lossy(msg));
        }
        return Err(e);
    }
    Ok(code.unwrap())
}

fn blob_bytes(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

impl Renderer {
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self> {
        unsafe {
            let mut device = None;
            let mut ctx = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )?;
            let device: ID3D11Device = device.unwrap();
            let ctx = ctx.unwrap();
            let dxgi_device: IDXGIDevice = device.cast()?;
            let factory: IDXGIFactory2 = dxgi_device.GetAdapter()?.GetParent()?;

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swapchain = factory.CreateSwapChainForComposition(&device, &desc, None)?;

            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            target.SetRoot(&visual)?;
            dcomp.Commit()?;

            let vsb = compile(s!("vs"), s!("vs_4_0"))?;
            let psb = compile(s!("ps"), s!("ps_4_0"))?;
            let mut vs = None;
            device.CreateVertexShader(blob_bytes(&vsb), None, Some(&mut vs))?;
            let mut ps = None;
            device.CreatePixelShader(blob_bytes(&psb), None, Some(&mut ps))?;

            let mut cb = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Params>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )?;

            let sampler = |filter| -> Result<ID3D11SamplerState> {
                let mut s = None;
                device.CreateSamplerState(
                    &D3D11_SAMPLER_DESC {
                        Filter: filter,
                        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                        MaxLOD: f32::MAX,
                        ..Default::default()
                    },
                    Some(&mut s),
                )?;
                Ok(s.unwrap())
            };
            let linear = sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR)?;
            let point = sampler(D3D11_FILTER_MIN_MAG_MIP_POINT)?;

            let mut r = Self {
                device,
                dxgi_device,
                ctx,
                swapchain,
                rtv: None,
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                cb: cb.unwrap(),
                linear,
                point,
                src: None,
                width,
                height,
                _dcomp: dcomp,
                _target: target,
                _visual: visual,
            };
            r.create_rtv()?;
            Ok(r)
        }
    }

    fn create_rtv(&mut self) -> Result<()> {
        unsafe {
            let back: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            self.rtv = rtv;
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if width == self.width && height == self.height {
            return Ok(());
        }
        self.rtv = None;
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.swapchain.ResizeBuffers(2, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.width = width;
        self.height = height;
        self.create_rtv()
    }

    /// Copies a captured frame into our own shader-readable texture.
    pub fn upload(&mut self, frame: &ID3D11Texture2D) {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            frame.GetDesc(&mut desc);
            let reuse = matches!(&self.src, Some((_, _, w, h)) if *w == desc.Width && *h == desc.Height);
            if !reuse {
                self.src = None;
                let d = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                let mut tex = None;
                if self.device.CreateTexture2D(&d, None, Some(&mut tex)).is_err() {
                    return;
                }
                let tex = tex.unwrap();
                let mut srv = None;
                if self.device.CreateShaderResourceView(&tex, None, Some(&mut srv)).is_err() {
                    return;
                }
                self.src = Some((tex, srv.unwrap(), desc.Width, desc.Height));
            }
            if let Some((tex, ..)) = &self.src {
                self.ctx.CopyResource(tex, frame);
            }
        }
    }

    /// Size of the uploaded texture, if any frame has arrived yet.
    pub fn source_size(&self) -> Option<(u32, u32)> {
        self.src.as_ref().map(|(_, _, w, h)| (*w, *h))
    }

    pub fn draw(&mut self, p: &Params, nearest: bool) -> Result<()> {
        let (Some(rtv), Some((_, srv, _, _))) = (&self.rtv, &self.src) else { return Ok(()) };
        unsafe {
            let ctx = &self.ctx;
            ctx.UpdateSubresource(&self.cb, 0, None, p as *const Params as *const _, 0, 0);
            ctx.ClearRenderTargetView(rtv, &[0.0; 4]);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.width as f32,
                Height: self.height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            let smp = if nearest { &self.point } else { &self.linear };
            ctx.PSSetSamplers(0, Some(&[Some(smp.clone())]));
            ctx.Draw(3, 0);
            self.swapchain.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    /// Drops the last captured image so a stale frame isn't shown when the lens reopens.
    pub fn clear_source(&mut self) {
        self.src = None;
    }
}
