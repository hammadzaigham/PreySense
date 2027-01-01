// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Demand-driven DXGI Desktop Duplication + D3D11 compute shader Screen Mirror.
//!
//! Only creates a D3D11 device on the adapter driving the Windows primary display
//! (`AttachedToDesktop && DesktopCoordinates.left == 0 && top == 0`) — never
//! enumerating or waking a sleeping secondary dGPU unnecessarily. No capture
//! session exists while Screen Mirror is idle, suspended, or display-off.

use std::fmt;

use preysense_contracts::lifecycle::SubsystemLifecycleState;
use preysense_contracts::lighting::LightingRgb;

/// Frame capture backend trait so Screen Mirror is fully unit-testable without a GPU.
pub trait ScreenCapture: Send {
    /// Writes packed `0x00RRGGBB` samples into `pixels` (`WIDTH * HEIGHT`).
    /// Returns `Ok(true)` if a fresh frame was acquired, `Ok(false)` on timeout/no-change.
    fn try_sample(&mut self, pixels: &mut [u32]) -> Result<bool, String>;
}

/// Display rotation variants matching `DXGI_MODE_ROTATION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DisplayRotation {
    #[default]
    Identity,
    Rotate90,
    Rotate180,
    Rotate270,
}

/// Transforms normalized UV coordinates according to display rotation.
pub fn rotation_uv(rotation: DisplayRotation, u: f64, v: f64) -> (f64, f64) {
    match rotation {
        DisplayRotation::Identity => (u, v),
        DisplayRotation::Rotate90 => (v, 1.0 - u),
        DisplayRotation::Rotate180 => (1.0 - u, 1.0 - v),
        DisplayRotation::Rotate270 => (1.0 - v, u),
    }
}

/// Compresses linear scRGB floats (HDR-safe hue preservation) into sRGB `u8`.
pub fn scrgb_to_srgb_byte(channel: f32) -> u8 {
    let c = channel.max(0.0);
    let srgb = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Compresses an RGB triple of linear scRGB values into display sRGB preserving hue.
pub fn scrgb_to_srgb(r: f32, g: f32, b: f32) -> LightingRgb {
    let (mut r, mut g, mut b) = (r.max(0.0), g.max(0.0), b.max(0.0));
    let peak = r.max(g.max(b)).max(1.0);
    r /= peak;
    g /= peak;
    b /= peak;
    LightingRgb::new(
        scrgb_to_srgb_byte(r),
        scrgb_to_srgb_byte(g),
        scrgb_to_srgb_byte(b),
    )
}

/// Builds the D3D11 HLSL compute shader source for the 48×24 downsampling grid.
pub fn build_compute_shader_hlsl(rotation: DisplayRotation, linear_scrgb: bool) -> String {
    let uv_expr = match rotation {
        DisplayRotation::Identity => "uv",
        DisplayRotation::Rotate90 => "float2(uv.y, 1 - uv.x)",
        DisplayRotation::Rotate180 => "1 - uv",
        DisplayRotation::Rotate270 => "float2(1 - uv.y, uv.x)",
    };
    let linear_flag = if linear_scrgb { "true" } else { "false" };
    format!(
        r#"Texture2D<float4> desktop : register(t0);
RWTexture2D<uint> grid : register(u0);
[numthreads(8,8,1)]
void main(uint3 id : SV_DispatchThreadID) {{
    uint w, h;
    desktop.GetDimensions(w, h);
    int2 maxCoord = int2(max(w, 1u) - 1u, max(h, 1u) - 1u);
    float3 rgb = 0;
    for (uint y = 0; y < 8; y++)
    for (uint x = 0; x < 8; x++) {{
        float2 uv = (id.xy + (float2(x, y) + 0.5) / 8) / float2({w}, {h});
        int2 coord = clamp(int2(({uv_expr}) * float2(w, h)), int2(0, 0), maxCoord);
        rgb += desktop.Load(int3(coord, 0)).rgb;
    }}
    rgb = max(rgb / 64, 0);
    if ({linear_flag}) {{
        rgb /= max(1, max(rgb.r, max(rgb.g, rgb.b)));
        float3 safeRgb = max(rgb, 1e-6);
        rgb = lerp(12.92 * rgb, 1.055 * pow(safeRgb, 1.0 / 2.4) - 0.055, step(0.0031308, rgb));
    }}
    uint3 c = round(saturate(rgb) * 255);
    grid[id.xy] = (c.r << 16) | (c.g << 8) | c.b;
}}"#,
        w = ScreenGrid::WIDTH,
        h = ScreenGrid::HEIGHT
    )
}

/// Reduced 48×24 screen color grid shared by all lighting outputs.
pub struct ScreenGrid {
    samples: Vec<u32>,
    colors: Vec<LightingRgb>,
    capture: Option<Box<dyn ScreenCapture>>,
    next_sample: f64,
    consecutive_failures: u32,
    initialized: bool,
    settling: bool,
    last_change: f64,
    is_still: bool,
    state: SubsystemLifecycleState,
}

impl fmt::Debug for ScreenGrid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScreenGrid")
            .field("initialized", &self.initialized)
            .field("is_still", &self.is_still)
            .field("state", &self.state)
            .field("has_capture", &self.capture.is_some())
            .finish()
    }
}

impl Default for ScreenGrid {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenGrid {
    pub const WIDTH: usize = 48;
    pub const HEIGHT: usize = 24;
    pub const MAX_FPS: u32 = 15;
    pub const STILL_FPS: u32 = 5;
    pub const STILL_THRESHOLD_SECONDS: f64 = 0.6;
    pub const RETRY_COOLDOWN_SECONDS: f64 = 3.0;
    pub const MAX_RETRY_COOLDOWN_SECONDS: f64 = 60.0;
    const BLEND_FACTOR: f64 = 0.72;

    pub fn retry_cooldown_seconds(consecutive_failures: u32) -> f64 {
        let shift = consecutive_failures.saturating_sub(1).min(5);
        (Self::RETRY_COOLDOWN_SECONDS * f64::from(1u32 << shift))
            .min(Self::MAX_RETRY_COOLDOWN_SECONDS)
    }

    pub fn new() -> Self {
        let len = Self::WIDTH * Self::HEIGHT;
        Self {
            samples: vec![0; len],
            colors: vec![LightingRgb::BLACK; len],
            capture: None,
            next_sample: 0.0,
            consecutive_failures: 0,
            initialized: false,
            settling: false,
            last_change: 0.0,
            is_still: false,
            state: SubsystemLifecycleState::Uninitialized,
        }
    }

    pub fn is_still(&self) -> bool {
        self.is_still
    }

    pub fn is_in_cooldown(&self) -> bool {
        self.capture.is_none() && self.consecutive_failures > 0
    }

    pub fn state(&self) -> SubsystemLifecycleState {
        self.state
    }

    pub fn colors(&self) -> &[LightingRgb] {
        &self.colors
    }

    /// Updates the grid if its rate window is due; returns `Err` on capture failure
    /// after releasing the capture session and setting a 3-second retry cooldown.
    pub fn update<F>(&mut self, now: f64, fps: u32, factory: F) -> Result<(), String>
    where
        F: FnOnce() -> Result<Box<dyn ScreenCapture>, String>,
    {
        // Guard against clock rewinds so cooldown never stalls permanently.
        if now + 0.001 < self.next_sample
            && self.next_sample - now <= Self::MAX_RETRY_COOLDOWN_SECONDS + 1.0
        {
            return Ok(());
        }
        let fps = fps.max(1);
        let result = (|| -> Result<bool, String> {
            if self.capture.is_none() {
                self.state = SubsystemLifecycleState::Starting;
                let cap = factory()?;
                self.capture = Some(cap);
                self.state = SubsystemLifecycleState::Active;
            }
            let cap = self
                .capture
                .as_mut()
                .ok_or_else(|| "screen capture unavailable".to_string())?;
            cap.try_sample(&mut self.samples)
        })();

        let fresh = match result {
            Ok(fresh) => {
                self.consecutive_failures = 0;
                fresh
            }
            Err(err) => {
                let failures = self.consecutive_failures.saturating_add(1);
                self.release();
                self.consecutive_failures = failures;
                self.next_sample = now + Self::retry_cooldown_seconds(failures);
                return Err(err);
            }
        };

        if fresh {
            self.last_change = now;
        }
        self.is_still = !fresh && (now - self.last_change) >= Self::STILL_THRESHOLD_SECONDS;
        let effective_fps = if self.is_still {
            Self::STILL_FPS.min(fps)
        } else {
            fps
        };
        self.next_sample = now + 1.0 / effective_fps as f64;

        // Settle the last blend once when motion stops, then keep cached colors.
        if !fresh && !self.settling {
            return Ok(());
        }
        self.settling = fresh && self.initialized;

        for (i, &c) in self.samples.iter().enumerate() {
            let target = LightingRgb::new((c >> 16) as u8, (c >> 8) as u8, c as u8);
            self.colors[i] = if self.initialized && fresh {
                lerp_rgb(self.colors[i], target, Self::BLEND_FACTOR)
            } else {
                target
            };
        }
        self.initialized = true;
        Ok(())
    }

    /// Computes average RGB over the clamped tile rectangle `[left, right) × [top, bottom)`.
    pub fn average(&self, left: usize, top: usize, right: usize, bottom: usize) -> LightingRgb {
        let l = left.min(Self::WIDTH);
        let t = top.min(Self::HEIGHT);
        let r = right.min(Self::WIDTH);
        let b = bottom.min(Self::HEIGHT);
        if r <= l || b <= t {
            return LightingRgb::BLACK;
        }
        let mut sr = 0u32;
        let mut sg = 0u32;
        let mut sb = 0u32;
        for y in t..b {
            for x in l..r {
                let c = self.colors[y * Self::WIDTH + x];
                sr += c.r as u32;
                sg += c.g as u32;
                sb += c.b as u32;
            }
        }
        let n = ((r - l) * (b - t)) as u32;
        LightingRgb::new((sr / n) as u8, (sg / n) as u8, (sb / n) as u8)
    }

    /// Releases capture resources deterministically and clears cached colors.
    pub fn release(&mut self) {
        self.capture = None;
        self.initialized = false;
        self.settling = false;
        self.is_still = false;
        self.last_change = 0.0;
        self.next_sample = 0.0;
        self.consecutive_failures = 0;
        self.samples.fill(0);
        self.colors.fill(LightingRgb::BLACK);
        self.state = SubsystemLifecycleState::Stopped;
    }
}

impl Drop for ScreenGrid {
    fn drop(&mut self) {
        self.release();
    }
}

fn lerp_rgb(a: LightingRgb, b: LightingRgb, t: f64) -> LightingRgb {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| -> u8 {
        ((x as f64 + (y as f64 - x as f64) * t).round()).clamp(0.0, 255.0) as u8
    };
    LightingRgb::new(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b))
}

/// Native Windows DXGI Desktop Duplication + D3D11 compute shader capture session.
///
/// Dynamically loads `d3d11.dll` and `d3dcompiler_47.dll` from `System32` only when
/// Screen Mirror opens so the main binary carries zero static imports for either DLL
/// and tray/dashboard startup never maps them when Screen Mirror is inactive.
#[cfg(windows)]
pub struct WindowsScreenCapture {
    device: preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    duplication: preysense_platform::windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
    grid_tex: preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    readback_tex: preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    uav: preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11UnorderedAccessView,
    shaders: [Option<preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11ComputeShader>; 2],
    has_sampled: bool,
    copy_tex: Option<preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    copy_srv: Option<
        preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView,
    >,
    copy_tex_key: Option<(
        u32,
        u32,
        preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    )>,
    rotation: DisplayRotation,
    // Keep d3d11.dll loaded until after all COM interfaces above are dropped.
    _d3d11_lib: preysense_platform::win32::OwnedLibrary,
}

#[cfg(windows)]
type D3D11CreateDeviceFn = unsafe extern "system" fn(
    p_adapter: *mut core::ffi::c_void,
    driver_type: i32,
    software: *mut core::ffi::c_void,
    flags: u32,
    p_feature_levels: *const i32,
    feature_levels: u32,
    sdk_version: u32,
    pp_device: *mut Option<preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11Device>,
    p_feature_level: *mut i32,
    pp_immediate_context:
        *mut Option<preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext>,
) -> preysense_platform::windows_core::HRESULT;

#[cfg(windows)]
type D3DCompileFn = unsafe extern "system" fn(
    p_src_data: *const core::ffi::c_void,
    src_data_size: usize,
    p_source_name: *const u8,
    p_defines: *const core::ffi::c_void,
    p_include: *mut core::ffi::c_void,
    p_entrypoint: *const u8,
    p_target: *const u8,
    flags1: u32,
    flags2: u32,
    pp_code: *mut Option<preysense_platform::windows::Win32::Graphics::Direct3D::ID3DBlob>,
    pp_error_msgs: *mut Option<preysense_platform::windows::Win32::Graphics::Direct3D::ID3DBlob>,
) -> preysense_platform::windows_core::HRESULT;

#[cfg(windows)]
impl fmt::Debug for WindowsScreenCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowsScreenCapture")
            .field("rotation", &self.rotation)
            .finish_non_exhaustive()
    }
}

#[cfg(windows)]
impl WindowsScreenCapture {
    /// Opens duplication strictly on the adapter driving the primary desktop output (`0,0`).
    pub fn open() -> Result<Self, String> {
        use preysense_platform::win32::OwnedLibrary;
        use preysense_platform::windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
        use preysense_platform::windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use preysense_platform::windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_UNORDERED_ACCESS, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
            ID3D11Device, ID3D11DeviceContext,
        };
        use preysense_platform::windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
            DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_MODE_ROTATION_ROTATE90,
            DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC,
        };
        use preysense_platform::windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1, IDXGIOutput1,
            IDXGIOutput5,
        };
        use preysense_platform::windows_core::Interface;

        let d3d11_lib = OwnedLibrary::load_system("d3d11.dll")
            .map_err(|e| format!("LoadLibraryExW(d3d11.dll): {e}"))?;
        let d3d11_create_addr = d3d11_lib
            .get_proc_address("D3D11CreateDevice")
            .ok_or_else(|| "D3D11CreateDevice export not found in d3d11.dll".to_string())?;
        // SAFETY: `d3d11_create_addr` resolves the documented Windows x64 `D3D11CreateDevice`
        // entry point from System32 `d3d11.dll`.
        let d3d11_create_device: D3D11CreateDeviceFn =
            unsafe { core::mem::transmute(d3d11_create_addr) };

        // SAFETY: Standard DXGI factory creation.
        let factory: IDXGIFactory1 =
            unsafe { CreateDXGIFactory1() }.map_err(|e| format!("CreateDXGIFactory1: {e}"))?;

        let supported_formats = [
            DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            DXGI_FORMAT_R10G10B10A2_UNORM,
        ];
        let mut last_err: Option<String> = None;
        let mut adapter_idx = 0u32;
        // SAFETY: Enumerating DXGI adapters on a valid factory interface.
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_idx) } {
            adapter_idx += 1;
            // Skip software/WARP adapters (e.g. Microsoft Basic Render Driver) which
            // always return DXGI_ERROR_UNSUPPORTED for Desktop Duplication.
            // SAFETY: GetDesc1 reads static adapter metadata without waking a sleeping GPU.
            if let Ok(adapter_desc) = unsafe { adapter.GetDesc1() }
                && (adapter_desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0
            {
                continue;
            }
            let mut output_idx = 0u32;
            // SAFETY: Enumerating outputs attached to the current DXGI adapter.
            while let Ok(output) = unsafe { adapter.EnumOutputs(output_idx) } {
                output_idx += 1;
                // SAFETY: GetDesc reads DXGI_OUTPUT_DESC metadata only without waking GPU.
                let desc = match unsafe { output.GetDesc() } {
                    Ok(d) => d,
                    Err(_) => continue,
                };
                if !desc.AttachedToDesktop.as_bool()
                    || desc.DesktopCoordinates.left != 0
                    || desc.DesktopCoordinates.top != 0
                {
                    continue;
                }

                let rotation = if desc.Rotation == DXGI_MODE_ROTATION_ROTATE90 {
                    DisplayRotation::Rotate90
                } else if desc.Rotation == DXGI_MODE_ROTATION_ROTATE180 {
                    DisplayRotation::Rotate180
                } else if desc.Rotation == DXGI_MODE_ROTATION_ROTATE270 {
                    DisplayRotation::Rotate270
                } else {
                    DisplayRotation::Identity
                };

                let levels = [D3D_FEATURE_LEVEL_11_0.0];
                let mut device: Option<ID3D11Device> = None;
                let mut context: Option<ID3D11DeviceContext> = None;
                // SAFETY: Create D3D11 device strictly on the adapter owning the primary output.
                let hr = unsafe {
                    d3d11_create_device(
                        adapter.as_raw(),
                        D3D_DRIVER_TYPE_UNKNOWN.0,
                        core::ptr::null_mut(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT.0,
                        levels.as_ptr(),
                        levels.len() as u32,
                        D3D11_SDK_VERSION,
                        &mut device,
                        core::ptr::null_mut(),
                        &mut context,
                    )
                };
                if let Err(e) = hr.ok() {
                    last_err = Some(format!("D3D11CreateDevice failed: {e}"));
                    continue;
                }
                let (Some(device), Some(context)) = (device, context) else {
                    last_err = Some("D3D11 device or context was null".to_string());
                    continue;
                };

                // Prefer IDXGIOutput5::DuplicateOutput1 (explicit formats for HDR/10-bit/hybrid
                // outputs where legacy IDXGIOutput1::DuplicateOutput can return DXGI_ERROR_UNSUPPORTED).
                // Fall back to IDXGIOutput1::DuplicateOutput if Output5 is unavailable or fails.
                let duplication = match output.cast::<IDXGIOutput5>() {
                    Ok(output5) => {
                        // SAFETY: DuplicateOutput1 with a valid static format slice on its owning device.
                        unsafe { output5.DuplicateOutput1(&device, 0, &supported_formats) }.or_else(
                            |e1| match output.cast::<IDXGIOutput1>() {
                                Ok(primary) => {
                                    // SAFETY: Fallback to legacy DuplicateOutput on its owning device.
                                    unsafe { primary.DuplicateOutput(&device) }.map_err(|e| {
                                        format!("DuplicateOutput failed: {e} (DuplicateOutput1: {e1})")
                                    })
                                }
                                Err(_) => Err(format!("DuplicateOutput1 failed: {e1}")),
                            },
                        )
                    }
                    Err(_) => match output.cast::<IDXGIOutput1>() {
                        Ok(primary) => {
                            // SAFETY: Duplicate primary desktop output on its owning D3D11 device.
                            unsafe { primary.DuplicateOutput(&device) }
                                .map_err(|e| format!("DuplicateOutput failed: {e}"))
                        }
                        Err(e) => Err(format!("IDXGIOutput1 cast failed: {e}")),
                    },
                };
                let duplication = match duplication {
                    Ok(d) => d,
                    Err(e) => {
                        // Keep searching remaining adapters/outputs (e.g. Optimus or virtual display).
                        last_err = Some(e);
                        continue;
                    }
                };

                let grid_desc = D3D11_TEXTURE2D_DESC {
                    Width: ScreenGrid::WIDTH as u32,
                    Height: ScreenGrid::HEIGHT as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R32_UINT,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut grid_tex = None;
                // SAFETY: Valid texture descriptor on live device.
                unsafe { device.CreateTexture2D(&grid_desc, None, Some(&mut grid_tex)) }
                    .map_err(|e| format!("CreateTexture2D grid failed: {e}"))?;
                let grid_tex = grid_tex.ok_or_else(|| "grid texture was null".to_string())?;

                let mut uav = None;
                // SAFETY: Create default UAV matching R32_UINT grid texture.
                unsafe { device.CreateUnorderedAccessView(&grid_tex, None, Some(&mut uav)) }
                    .map_err(|e| format!("CreateUnorderedAccessView failed: {e}"))?;
                let uav = uav.ok_or_else(|| "grid UAV was null".to_string())?;

                let readback_desc = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..grid_desc
                };
                let mut readback_tex = None;
                // SAFETY: Valid staging texture descriptor on live device.
                unsafe { device.CreateTexture2D(&readback_desc, None, Some(&mut readback_tex)) }
                    .map_err(|e| format!("CreateTexture2D readback failed: {e}"))?;
                let readback_tex =
                    readback_tex.ok_or_else(|| "readback texture was null".to_string())?;

                return Ok(Self {
                    device,
                    context,
                    duplication,
                    grid_tex,
                    readback_tex,
                    uav,
                    shaders: [None, None],
                    has_sampled: false,
                    copy_tex: None,
                    copy_srv: None,
                    copy_tex_key: None,
                    rotation,
                    _d3d11_lib: d3d11_lib,
                });
            }
        }

        Err(last_err.unwrap_or_else(|| "No primary display available.".into()))
    }

    fn compile_sampler(
        &self,
        linear_scrgb: bool,
    ) -> Result<preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11ComputeShader, String>
    {
        use preysense_platform::win32::OwnedLibrary;
        use preysense_platform::windows::Win32::Graphics::Direct3D::ID3DBlob;

        let compiler_lib = OwnedLibrary::load_system("d3dcompiler_47.dll")
            .map_err(|e| format!("LoadLibraryExW(d3dcompiler_47.dll): {e}"))?;
        let d3d_compile_addr = compiler_lib
            .get_proc_address("D3DCompile")
            .ok_or_else(|| "D3DCompile export not found in d3dcompiler_47.dll".to_string())?;
        // SAFETY: `d3d_compile_addr` resolves the documented Windows x64 `D3DCompile`
        // entry point from System32 `d3dcompiler_47.dll`.
        let d3d_compile: D3DCompileFn = unsafe { core::mem::transmute(d3d_compile_addr) };

        let source = build_compute_shader_hlsl(self.rotation, linear_scrgb);
        let mut blob: Option<ID3DBlob> = None;
        let mut err_blob: Option<ID3DBlob> = None;
        // SAFETY: Valid UTF-8/ASCII HLSL source buffer and null-terminated entry/target strings.
        let hr = unsafe {
            d3d_compile(
                source.as_ptr().cast(),
                source.len(),
                c"ScreenMirror".as_ptr().cast(),
                core::ptr::null(),
                core::ptr::null_mut(),
                c"main".as_ptr().cast(),
                c"cs_5_0".as_ptr().cast(),
                0,
                0,
                &mut blob,
                &mut err_blob,
            )
        };
        drop(err_blob);
        if let Err(e) = hr.ok() {
            drop(blob);
            return Err(format!("HLSL compile failed: {e}"));
        }
        let blob = blob.ok_or_else(|| "D3DCompile returned null blob".to_string())?;
        // SAFETY: Compiled bytecode blob is valid for GetBufferSize bytes.
        let bytes = unsafe {
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
        };
        let mut shader = None;
        // SAFETY: Valid cs_5_0 bytecode on D3D11.0 device.
        let create_res = unsafe {
            self.device
                .CreateComputeShader(bytes, None, Some(&mut shader))
        };
        // Drop COM blobs before `compiler_lib` unloads `d3dcompiler_47.dll`.
        drop(blob);
        drop(compiler_lib);
        create_res.map_err(|e| format!("CreateComputeShader failed: {e}"))?;
        shader.ok_or_else(|| "CreateComputeShader returned null".to_string())
    }
}

#[cfg(windows)]
impl ScreenCapture for WindowsScreenCapture {
    fn try_sample(&mut self, pixels: &mut [u32]) -> Result<bool, String> {
        use preysense_platform::windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_SHADER_RESOURCE, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
            D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Texture2D,
        };
        use preysense_platform::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
        use preysense_platform::windows::Win32::Graphics::Dxgi::{
            DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
        };
        use preysense_platform::windows_core::Interface;

        let expected = ScreenGrid::WIDTH * ScreenGrid::HEIGHT;
        if pixels.len() < expected {
            return Err("pixel buffer smaller than 48x24 grid".into());
        }

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: AcquireNextFrame with 0 ms timeout (non-blocking).
        let hr = unsafe {
            self.duplication
                .AcquireNextFrame(0, &mut frame_info, &mut resource)
        };
        if let Err(e) = hr {
            if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                return Ok(false);
            }
            return Err(format!("AcquireNextFrame failed: {e}"));
        }

        struct ReleaseGuard<'a>(
            &'a preysense_platform::windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
        );
        impl Drop for ReleaseGuard<'_> {
            fn drop(&mut self) {
                // SAFETY: Always pair ReleaseFrame with successful AcquireNextFrame.
                let _ = unsafe { self.0.ReleaseFrame() };
            }
        }
        let _guard = ReleaseGuard(&self.duplication);

        if frame_info.LastPresentTime == 0 && self.has_sampled {
            return Ok(false); // Pointer-only update.
        }
        let resource = resource.ok_or_else(|| "acquired desktop resource was null".to_string())?;
        let texture: ID3D11Texture2D = resource
            .cast()
            .map_err(|e| format!("ID3D11Texture2D cast failed: {e}"))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: Reads texture description from live surface.
        unsafe { texture.GetDesc(&mut desc) };

        let linear_scrgb = desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        let shader_idx = usize::from(linear_scrgb);
        if self.shaders[shader_idx].is_none() {
            let shader = self.compile_sampler(linear_scrgb)?;
            self.shaders[shader_idx] = Some(shader);
        }

        let srv: preysense_platform::windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView =
            if (desc.BindFlags & (D3D11_BIND_SHADER_RESOURCE.0 as u32)) == 0 {
                let copy_key = (desc.Width, desc.Height, desc.Format);
                if self.copy_tex.is_none()
                    || self.copy_srv.is_none()
                    || self.copy_tex_key != Some(copy_key)
                {
                    // Release previous desktop texture before allocating the replacement
                    // so two full-resolution surfaces are never resident at once.
                    self.copy_srv = None;
                    self.copy_tex = None;
                    self.copy_tex_key = None;
                    let copy_desc = D3D11_TEXTURE2D_DESC {
                        Width: desc.Width,
                        Height: desc.Height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: desc.Format,
                        SampleDesc: desc.SampleDesc,
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        CPUAccessFlags: 0,
                        MiscFlags: 0,
                    };
                    let mut copy = None;
                    // SAFETY: Create GPU copy texture with SRV bind flag.
                    unsafe {
                        self.device
                            .CreateTexture2D(&copy_desc, None, Some(&mut copy))
                    }
                    .map_err(|e| format!("CreateTexture2D copy failed: {e}"))?;
                    let copy = copy.ok_or_else(|| "copy texture was null".to_string())?;
                    let mut cached_srv = None;
                    // SAFETY: Create cached SRV matching the persistent copy texture.
                    unsafe {
                        self.device
                            .CreateShaderResourceView(&copy, None, Some(&mut cached_srv))
                    }
                    .map_err(|e| format!("CreateShaderResourceView failed: {e}"))?;
                    self.copy_tex = Some(copy);
                    self.copy_srv = cached_srv;
                    self.copy_tex_key = Some(copy_key);
                }
                let copy = self.copy_tex.as_ref().expect("copy texture initialized");
                // SAFETY: Copy desktop surface to shader-readable texture.
                unsafe { self.context.CopyResource(copy, &texture) };
                self.copy_srv.clone().expect("copy SRV initialized")
            } else {
                let mut srv = None;
                // SAFETY: Create SRV for the rotating shader-readable desktop texture.
                unsafe {
                    self.device
                        .CreateShaderResourceView(&texture, None, Some(&mut srv))
                }
                .map_err(|e| format!("CreateShaderResourceView failed: {e}"))?;
                srv.ok_or_else(|| "SRV was null".to_string())?
            };

        let shader = self.shaders[shader_idx].as_ref().expect("shader compiled");
        let srvs = [Some(srv)];
        let uavs = [Some(self.uav.clone())];
        // SAFETY: Dispatch 6x3 thread groups covering 48x24 grid (8x8 threads per group).
        unsafe {
            self.context.CSSetShader(shader, None);
            self.context.CSSetShaderResources(0, Some(&srvs));
            self.context
                .CSSetUnorderedAccessViews(0, 1, Some(uavs.as_ptr()), None);
            self.context.Dispatch(
                (ScreenGrid::WIDTH / 8) as u32,
                (ScreenGrid::HEIGHT / 8) as u32,
                1,
            );
            let clear_srvs = [None];
            let clear_uavs = [None];
            self.context.CSSetShaderResources(0, Some(&clear_srvs));
            self.context
                .CSSetUnorderedAccessViews(0, 1, Some(clear_uavs.as_ptr()), None);
            self.context
                .CopyResource(&self.readback_tex, &self.grid_tex);
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: Map staging readback texture for CPU read; paired with Unmap.
        unsafe {
            self.context
                .Map(&self.readback_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|e| format!("Map staging readback failed: {e}"))?;
        let row_pitch = mapped.RowPitch as usize;
        let min_row_bytes = ScreenGrid::WIDTH * core::mem::size_of::<u32>();
        let base_ptr = mapped.pData as *const u8;
        let copy_res = if base_ptr.is_null() {
            Err("staging readback map returned null pointer".to_string())
        } else if row_pitch < min_row_bytes {
            Err(format!(
                "staging readback row pitch {row_pitch} smaller than {min_row_bytes}"
            ))
        } else {
            for y in 0..ScreenGrid::HEIGHT {
                // SAFETY: D3D11 guarantees `row_pitch >= WIDTH * 4` bytes per row for HEIGHT rows,
                // and `pixels` is checked above to contain at least `WIDTH * HEIGHT` entries.
                unsafe {
                    let src = base_ptr.add(y * row_pitch);
                    let dst = pixels.as_mut_ptr().add(y * ScreenGrid::WIDTH).cast::<u8>();
                    core::ptr::copy_nonoverlapping(src, dst, min_row_bytes);
                }
            }
            Ok(())
        };
        // SAFETY: Always pair Unmap with successful Map.
        unsafe { self.context.Unmap(&self.readback_tex, 0) };
        copy_res?;
        self.has_sampled = true;
        Ok(true)
    }
}
