//! Direct3D 11, DXGI Composition SwapChain, DirectComposition, and Direct2D
//! GPU pipeline for Vellum's native overlay.

use std::ffi::c_void;
use std::mem::size_of;

use vellum_core::types::PaletteColors;
use windows::core::{s, Interface, Result, PCSTR};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_SOFT, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, CLSID_D2D1Shadow, D2D1CreateDevice, ID2D1Bitmap1, ID2D1Device,
    ID2D1DeviceContext, ID2D1Effect, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_CREATION_PROPERTIES,
    D2D1_DEBUG_LEVEL_NONE, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION,
    D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION, D2D1_SHADOW_PROP_COLOR,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1_THREADING_MODE_SINGLE_THREADED,
};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_DRIVER_TYPE_HARDWARE,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader,
    ID3D11RenderTargetView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER,
    D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD, D3D11_SDK_VERSION,
    D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    IDXGISwapChain2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

const LIQUID_MESH_HLSL: &str = include_str!("../../shaders/liquid_mesh.hlsl");

/// Constant buffer matching `cbuffer MeshConstants : register(b0)` in `liquid_mesh.hlsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MeshConstants {
    pub resolution: [f32; 2],
    pub time: f32,
    pub opacity: f32,
    pub corner_radius: f32,
    pub unlocked: f32,
    pub _pad0: [f32; 2],
    pub orbs: [[f32; 4]; 5],
    pub rim_color: [f32; 4],
}

/// Smooth 1.2s palette cross-fade state for Layout A / accent transitions.
#[derive(Clone, Debug)]
pub struct PaletteCrossfade {
    from: PaletteColors,
    to: PaletteColors,
    current: PaletteColors,
    elapsed_secs: f32,
    duration_secs: f32,
    active: bool,
}

impl Default for PaletteCrossfade {
    fn default() -> Self {
        let def = PaletteColors::default();
        Self {
            from: def,
            to: def,
            current: def,
            elapsed_secs: 1.2,
            duration_secs: 1.2,
            active: false,
        }
    }
}

impl PaletteCrossfade {
    pub fn set_target(&mut self, target: PaletteColors) {
        if target == self.to {
            return;
        }
        self.from = self.current;
        self.to = target;
        self.elapsed_secs = 0.0;
        self.active = true;
    }

    pub fn update(&mut self, dt_secs: f32) -> bool {
        if !self.active {
            return false;
        }
        self.elapsed_secs = (self.elapsed_secs + dt_secs.max(0.0)).min(self.duration_secs);
        let raw_t = if self.duration_secs > 0.0 {
            self.elapsed_secs / self.duration_secs
        } else {
            1.0
        };
        // Smoothstep ease
        let t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
        for i in 0..5 {
            for c in 0..4 {
                self.current.stops[i][c] =
                    self.from.stops[i][c] + (self.to.stops[i][c] - self.from.stops[i][c]) * t;
            }
        }
        if raw_t >= 1.0 {
            self.current = self.to;
            self.active = false;
        }
        true
    }

    pub fn current(&self) -> &PaletteColors {
        &self.current
    }
}

/// Compiles `liquid_mesh.hlsl` vertex and pixel shaders using `D3DCompile`.
pub fn compile_liquid_mesh_shaders() -> std::result::Result<(Vec<u8>, Vec<u8>), String> {
    let vs = compile_shader_stage(LIQUID_MESH_HLSL, s!("vs_main"), s!("vs_5_0"))?;
    let ps = compile_shader_stage(LIQUID_MESH_HLSL, s!("ps_main"), s!("ps_5_0"))?;
    Ok((vs, ps))
}

fn compile_shader_stage(
    source: &str,
    entry: PCSTR,
    target: PCSTR,
) -> std::result::Result<Vec<u8>, String> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let res = unsafe {
        D3DCompile(
            source.as_ptr() as *const c_void,
            source.len(),
            s!("liquid_mesh.hlsl"),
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
    if let Err(err) = res {
        let msg = errors
            .map(|b| unsafe {
                let slice =
                    std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
                String::from_utf8_lossy(slice).into_owned()
            })
            .unwrap_or_else(|| format!("D3DCompile failed: {err}"));
        return Err(msg);
    }
    let blob = code.ok_or_else(|| "D3DCompile returned null code blob".to_string())?;
    let bytes = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())
            .to_vec()
    };
    Ok(bytes)
}

/// Owns the D3D11 device, DirectComposition swapchain/visual, and Direct2D device context.
pub struct GpuContext {
    pub d3d_device: ID3D11Device,
    pub d3d_context: ID3D11DeviceContext,
    pub swap_chain: IDXGISwapChain2,
    pub waitable_object: HANDLE,
    pub dcomp_device: IDCompositionDevice,
    pub _dcomp_target: IDCompositionTarget,
    pub _dcomp_visual: IDCompositionVisual,
    pub _d2d_device: ID2D1Device,
    pub d2d_context: ID2D1DeviceContext,
    pub d2d_target: Option<ID2D1Bitmap1>,
    pub d3d_rtv: Option<ID3D11RenderTargetView>,
    pub mesh_vs: ID3D11VertexShader,
    pub mesh_ps: ID3D11PixelShader,
    pub mesh_cb: ID3D11Buffer,
    pub gaussian_blur: ID2D1Effect,
    pub shadow_effect: ID2D1Effect,
    pub width: u32,
    pub height: u32,
    pub dpi: f32,
}

impl GpuContext {
    /// Initializes D3D11, DXGI Composition swapchain, DirectComposition tree,
    /// Direct2D device context, and Layout A HLSL shaders for `hwnd`.
    pub fn new(hwnd: HWND, width: u32, height: u32, dpi: f32) -> Result<Self> {
        let width = width.max(1);
        let height = height.max(1);

        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let mut d3d_device: Option<ID3D11Device> = None;
        let mut d3d_context: Option<ID3D11DeviceContext> = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                Some(&mut d3d_context),
            )?;
        }
        let d3d_device = d3d_device.expect("D3D11CreateDevice returned device");
        let d3d_context = d3d_context.expect("D3D11CreateDevice returned context");
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;

        let dxgi_factory: IDXGIFactory2 =
            unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))? };

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: Default::default(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
        };

        let swap_chain1: IDXGISwapChain1 =
            unsafe { dxgi_factory.CreateSwapChainForComposition(&d3d_device, &sc_desc, None)? };
        let swap_chain: IDXGISwapChain2 = swap_chain1.cast()?;
        unsafe {
            swap_chain.SetMaximumFrameLatency(1)?;
        }
        let waitable_object = unsafe { swap_chain.GetFrameLatencyWaitableObject() };

        // DirectComposition tree
        let dcomp_device: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi_device)? };
        let dcomp_target = unsafe { dcomp_device.CreateTargetForHwnd(hwnd, true)? };
        let dcomp_visual = unsafe { dcomp_device.CreateVisual()? };
        unsafe {
            dcomp_visual.SetContent(&swap_chain)?;
            dcomp_target.SetRoot(&dcomp_visual)?;
            dcomp_device.Commit()?;
        }

        // Direct2D device & context
        let d2d_props = D2D1_CREATION_PROPERTIES {
            threadingMode: D2D1_THREADING_MODE_SINGLE_THREADED,
            debugLevel: D2D1_DEBUG_LEVEL_NONE,
            options: D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
        };
        let d2d_device: ID2D1Device = unsafe { D2D1CreateDevice(&dxgi_device, Some(&d2d_props))? };
        let d2d_context: ID2D1DeviceContext =
            unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };
        unsafe {
            d2d_context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            d2d_context.SetDpi(dpi, dpi);
        }

        // Compile and create HLSL shaders for Layout A
        let (vs_bytes, ps_bytes) = compile_liquid_mesh_shaders()
            .map_err(|msg| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, msg))?;
        let mut mesh_vs = None;
        let mut mesh_ps = None;
        unsafe {
            d3d_device.CreateVertexShader(&vs_bytes, None, Some(&mut mesh_vs))?;
            d3d_device.CreatePixelShader(&ps_bytes, None, Some(&mut mesh_ps))?;
        }
        let mesh_vs = mesh_vs.expect("CreateVertexShader");
        let mesh_ps = mesh_ps.expect("CreatePixelShader");

        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<MeshConstants>() as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut mesh_cb = None;
        unsafe {
            d3d_device.CreateBuffer(&cb_desc, None, Some(&mut mesh_cb))?;
        }
        let mesh_cb = mesh_cb.expect("CreateBuffer");

        // Reusable Direct2D GPU effects
        let gaussian_blur = unsafe { d2d_context.CreateEffect(&CLSID_D2D1GaussianBlur)? };
        let shadow_effect = unsafe { d2d_context.CreateEffect(&CLSID_D2D1Shadow)? };

        let mut gpu = Self {
            d3d_device,
            d3d_context,
            swap_chain,
            waitable_object,
            dcomp_device,
            _dcomp_target: dcomp_target,
            _dcomp_visual: dcomp_visual,
            _d2d_device: d2d_device,
            d2d_context,
            d2d_target: None,
            d3d_rtv: None,
            mesh_vs,
            mesh_ps,
            mesh_cb,
            gaussian_blur,
            shadow_effect,
            width,
            height,
            dpi,
        };
        gpu.bind_backbuffer(dpi)?;
        Ok(gpu)
    }

    /// Resizes the swapchain and rebinds both D3D11 RTV and D2D1 bitmap target.
    pub fn resize(&mut self, width: u32, height: u32, dpi: f32) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width
            && height == self.height
            && (dpi - self.dpi).abs() < 0.1
            && self.d2d_target.is_some()
        {
            return Ok(());
        }
        self.width = width;
        self.height = height;
        self.dpi = dpi;

        unsafe {
            self.d2d_context.SetTarget(None);
            self.d3d_context.OMSetRenderTargets(None, None);
        }
        self.d2d_target = None;
        self.d3d_rtv = None;

        unsafe {
            self.swap_chain.ResizeBuffers(
                2,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
            )?;
        }
        self.bind_backbuffer(dpi)
    }

    fn bind_backbuffer(&mut self, dpi: f32) -> Result<()> {
        let backbuffer_tex: ID3D11Texture2D = unsafe { self.swap_chain.GetBuffer(0)? };
        let mut rtv = None;
        unsafe {
            self.d3d_device
                .CreateRenderTargetView(&backbuffer_tex, None, Some(&mut rtv))?;
        }
        self.d3d_rtv = rtv;

        let dxgi_surface: IDXGISurface = backbuffer_tex.cast()?;
        let bmp_props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let target_bmp = unsafe {
            self.d2d_context
                .CreateBitmapFromDxgiSurface(&dxgi_surface, Some(&bmp_props))?
        };
        unsafe {
            self.d2d_context.SetDpi(dpi, dpi);
            self.d2d_context.SetTarget(&target_bmp);
        }
        self.d2d_target = Some(target_bmp);
        Ok(())
    }

    /// Renders Layout A's frosted liquid mesh card directly via D3D11 HLSL shader.
    pub fn draw_liquid_mesh_background(&self, constants: &MeshConstants) -> Result<()> {
        let Some(rtv) = &self.d3d_rtv else {
            return Ok(());
        };
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.d3d_context.Map(
                &self.mesh_cb,
                0,
                D3D11_MAP_WRITE_DISCARD,
                0,
                Some(&mut mapped),
            )?;
            std::ptr::copy_nonoverlapping(
                constants as *const MeshConstants,
                mapped.pData as *mut MeshConstants,
                1,
            );
            self.d3d_context.Unmap(&self.mesh_cb, 0);

            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.width as f32,
                Height: self.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            self.d3d_context.RSSetViewports(Some(&[vp]));
            self.d3d_context
                .OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.d3d_context.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 0.0]);
            self.d3d_context
                .IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.d3d_context.VSSetShader(&self.mesh_vs, None);
            self.d3d_context.PSSetShader(&self.mesh_ps, None);
            self.d3d_context
                .PSSetConstantBuffers(0, Some(&[Some(self.mesh_cb.clone())]));
            self.d3d_context.Draw(3, 0);
            self.d3d_context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }

    /// Clears the swapchain backbuffer to transparent black for Layout B.
    pub fn clear_transparent(&self) {
        if let Some(rtv) = &self.d3d_rtv {
            unsafe {
                self.d3d_context.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 0.0]);
            }
        }
    }

    /// Begins a Direct2D drawing pass on the swapchain target.
    pub fn begin_d2d(&self) {
        unsafe {
            self.d2d_context.BeginDraw();
        }
    }

    /// Ends the Direct2D drawing pass, presents the swapchain, and commits DirectComposition.
    pub fn end_d2d_and_present(&self) -> Result<()> {
        unsafe {
            self.d2d_context.EndDraw(None, None)?;
            self.swap_chain.Present(1, Default::default()).ok()?;
            self.dcomp_device.Commit()?;
        }
        Ok(())
    }

    /// Configures the reusable `CLSID_D2D1GaussianBlur` effect for a given input bitmap and sigma.
    pub fn configure_gaussian_blur(
        &self,
        input: &ID2D1Bitmap1,
        sigma: f32,
    ) -> Result<ID2D1Effect> {
        unsafe {
            self.gaussian_blur.SetInput(0, input, true);
            let sigma_bytes = sigma.to_le_bytes();
            self.gaussian_blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                Default::default(),
                &sigma_bytes,
            )?;
            let border_bytes = (D2D1_BORDER_MODE_SOFT.0 as u32).to_le_bytes();
            self.gaussian_blur.SetValue(
                D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                Default::default(),
                &border_bytes,
            )?;
        }
        Ok(self.gaussian_blur.clone())
    }

    /// Configures the reusable `CLSID_D2D1Shadow` effect for Layout B ambient/drop shadows.
    pub fn configure_shadow(
        &self,
        input: &ID2D1Bitmap1,
        blur_sigma: f32,
        color: D2D1_COLOR_F,
    ) -> Result<ID2D1Effect> {
        unsafe {
            self.shadow_effect.SetInput(0, input, true);
            let sigma_bytes = blur_sigma.to_le_bytes();
            self.shadow_effect.SetValue(
                D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION.0 as u32,
                Default::default(),
                &sigma_bytes,
            )?;
            let color_floats = [color.r, color.g, color.b, color.a];
            let color_bytes = std::slice::from_raw_parts(
                color_floats.as_ptr() as *const u8,
                size_of::<[f32; 4]>(),
            );
            self.shadow_effect.SetValue(
                D2D1_SHADOW_PROP_COLOR.0 as u32,
                Default::default(),
                color_bytes,
            )?;
        }
        Ok(self.shadow_effect.clone())
    }
}
