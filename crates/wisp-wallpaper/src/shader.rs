//! Single-pass 3D-engine `NV12 -> BGRA8` conversion + bilinear scaling.
//!
//! One fullscreen triangle per new video frame samples the DXVA luma (`R8`) and chroma (`R8G8`)
//! planes directly and writes the monitor-sized back buffer. Unlike `VideoProcessorBlt`, this never
//! touches the video-processing engine, which on Intel iGPUs costs ~28% `VideoProcessing` + ~7% `3D`
//! to downscale a 4K48 stream; the shader pass is a small fraction of that.

use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_SRV_DIMENSION_TEXTURE2DARRAY, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC,
    D3D11_COMPARISON_NEVER, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_SAMPLER_DESC,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_ARRAY_SRV,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
    ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM,
};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain1;
use windows::core::{Interface, PCSTR, s};
use wisp_core::ScaleMode;

use crate::error::WallpaperError;
use crate::layout::compute_scale_rects;

const SHADER_SRC: &str = r"
cbuffer Params : register(b0) {
    float4 uv_rect;
    float4 row_r;
    float4 row_g;
    float4 row_b;
};
Texture2DArray<float>  plane_y  : register(t0);
Texture2DArray<float2> plane_uv : register(t1);
SamplerState bilinear : register(s0);

struct VsOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

VsOut vs_main(uint id : SV_VertexID) {
    float2 t = float2((id << 1) & 2, id & 2);
    VsOut o;
    o.pos = float4(t.x * 2.0 - 1.0, 1.0 - t.y * 2.0, 0.0, 1.0);
    o.uv = uv_rect.xy + t * (uv_rect.zw - uv_rect.xy);
    return o;
}

float4 ps_main(VsOut i) : SV_Target {
    float3 yuv = float3(plane_y.Sample(bilinear, float3(i.uv, 0.0)),
                        plane_uv.Sample(bilinear, float3(i.uv, 0.0)));
    float3 rgb = float3(dot(row_r.xyz, yuv) + row_r.w,
                        dot(row_g.xyz, yuv) + row_g.w,
                        dot(row_b.xyz, yuv) + row_b.w);
    return float4(saturate(rgb), 1.0);
}
";

/// Constant buffer layout shared by both shader stages (64 bytes, 16-byte aligned rows).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct ShaderParams {
    uv_rect: [f32; 4],
    rows: [[f32; 4]; 3],
}

/// Studio-range (16-235 / 16-240) `Y'CbCr` -> full-range `R'G'B'` rows: `c = dot(row.xyz, yuv) + row.w`.
#[must_use]
pub fn yuv_to_rgb_rows(bt709: bool) -> [[f32; 4]; 3] {
    let (kr, kb) = if bt709 {
        (0.2126_f32, 0.0722_f32)
    } else {
        (0.299_f32, 0.114_f32)
    };
    let kg = 1.0 - kr - kb;
    let luma_gain = 255.0 / 219.0;
    let chroma_gain = 255.0 / 224.0;
    let luma_offset = -16.0 / 255.0 * luma_gain;
    let chroma_mid = 128.0 / 255.0;
    let red_cr = 2.0 * (1.0 - kr) * chroma_gain;
    let blue_cb = 2.0 * (1.0 - kb) * chroma_gain;
    let green_from_blue_diff = -2.0 * (1.0 - kb) * kb / kg * chroma_gain;
    let green_from_red_diff = -2.0 * (1.0 - kr) * kr / kg * chroma_gain;
    [
        [luma_gain, 0.0, red_cr, luma_offset - red_cr * chroma_mid],
        [
            luma_gain,
            green_from_blue_diff,
            green_from_red_diff,
            luma_offset - (green_from_blue_diff + green_from_red_diff) * chroma_mid,
        ],
        [luma_gain, blue_cb, 0.0, luma_offset - blue_cb * chroma_mid],
    ]
}

/// `(scale mode, video size, DXVA array size)` the constant buffer was last built for.
type GeometryKey = (ScaleMode, (u32, u32), (u32, u32));

/// Device-level shader objects plus per-decoder-array view cache.
pub struct ShaderConverter {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    params: ID3D11Buffer,
    /// View over swap chain buffer 0 (renamed by the runtime to the current back buffer).
    rtv: ID3D11RenderTargetView,
    target: (u32, u32),
    /// DXVA texture array the cached plane views belong to, and its allocated size.
    source: Option<ID3D11Texture2D>,
    source_size: (u32, u32),
    /// `[luma, chroma]` views cached per DXVA array slice: no per-frame view creation.
    views: Vec<Option<[Option<ID3D11ShaderResourceView>; 2]>>,
    configured: Option<GeometryKey>,
    viewport: D3D11_VIEWPORT,
    clear_needed: bool,
}

impl ShaderConverter {
    pub fn new(
        device: &ID3D11Device,
        swap_chain: &IDXGISwapChain1,
        target: (u32, u32),
    ) -> Result<Self, WallpaperError> {
        let vs_blob = compile(s!("vs_main"), s!("vs_5_0"))?;
        let ps_blob = compile(s!("ps_main"), s!("ps_5_0"))?;

        let mut vs: Option<ID3D11VertexShader> = None;
        let mut ps: Option<ID3D11PixelShader> = None;
        // SAFETY: Bytecode slices come from successfully compiled blobs that outlive these calls.
        unsafe {
            device
                .CreateVertexShader(blob_bytes(&vs_blob), None, Some(&raw mut vs))
                .map_err(|e| WallpaperError::win("CreateVertexShader", e))?;
            device
                .CreatePixelShader(blob_bytes(&ps_blob), None, Some(&raw mut ps))
                .map_err(|e| WallpaperError::win("CreatePixelShader", e))?;
        }

        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler: Option<ID3D11SamplerState> = None;
        // SAFETY: `sampler_desc` is a fully initialized stack descriptor.
        unsafe { device.CreateSamplerState(&raw const sampler_desc, Some(&raw mut sampler)) }
            .map_err(|e| WallpaperError::win("CreateSamplerState", e))?;

        let buffer_desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<ShaderParams>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut params: Option<ID3D11Buffer> = None;
        // SAFETY: Creates a 64-byte constant buffer filled via UpdateSubresource on geometry changes.
        unsafe { device.CreateBuffer(&raw const buffer_desc, None, Some(&raw mut params)) }
            .map_err(|e| WallpaperError::win("CreateBuffer(params)", e))?;

        // SAFETY: Buffer 0 is the persistent logical back buffer for D3D11 flip-model swap chains.
        let backbuffer: ID3D11Texture2D = unsafe { swap_chain.GetBuffer(0) }
            .map_err(|e| WallpaperError::win("IDXGISwapChain1::GetBuffer(0)", e))?;
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        // SAFETY: Creates a default render target view over back buffer 0.
        unsafe { device.CreateRenderTargetView(&backbuffer, None, Some(&raw mut rtv)) }
            .map_err(|e| WallpaperError::win("CreateRenderTargetView", e))?;

        let missing = || WallpaperError::HardwareDecodeUnavailable("shader object is null".into());
        Ok(Self {
            vs: vs.ok_or_else(missing)?,
            ps: ps.ok_or_else(missing)?,
            sampler: sampler.ok_or_else(missing)?,
            params: params.ok_or_else(missing)?,
            rtv: rtv.ok_or_else(missing)?,
            target,
            source: None,
            source_size: (0, 0),
            views: Vec::new(),
            configured: None,
            viewport: D3D11_VIEWPORT::default(),
            clear_needed: false,
        })
    }

    /// Whether the decoder allocated its `NV12` array with `D3D11_BIND_SHADER_RESOURCE`.
    #[must_use]
    pub fn can_sample(texture: &ID3D11Texture2D) -> bool {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: GetDesc fills a plain descriptor value.
        unsafe { texture.GetDesc(&raw mut desc) };
        (desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32) != 0
    }

    /// Drops every cached reference to the DXVA texture array.
    pub fn release_source(&mut self) {
        self.views.clear();
        self.source = None;
        self.configured = None;
    }

    /// Converts + scales one DXVA slice into the current back buffer (caller holds the device lock).
    pub fn draw(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        slice: u32,
        video_size: (u32, u32),
        scale: ScaleMode,
    ) -> Result<(), WallpaperError> {
        if self
            .source
            .as_ref()
            .is_none_or(|t| t.as_raw() != texture.as_raw())
        {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: GetDesc fills a plain descriptor value.
            unsafe { texture.GetDesc(&raw mut desc) };
            self.views.clear();
            self.source = Some(texture.clone());
            self.source_size = (desc.Width.max(1), desc.Height.max(1));
            self.configured = None;
        }

        if self.configured != Some((scale, video_size, self.source_size)) {
            self.configure(context, video_size, scale);
        }

        let views = self.plane_views(device, texture, slice)?;
        // SAFETY: All bound objects are alive for the duration of the calls; the SRVs are unbound
        // right after Draw so the decoder array is never left bound to the pipeline.
        unsafe {
            if self.clear_needed {
                context.ClearRenderTargetView(&self.rtv, &[0.0, 0.0, 0.0, 1.0]);
            }
            context.OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            context.RSSetViewports(Some(&[self.viewport]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetInputLayout(None);
            context.VSSetShader(&self.vs, None);
            context.VSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetShader(&self.ps, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&views));
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None]));
        }
        Ok(())
    }

    fn configure(
        &mut self,
        context: &ID3D11DeviceContext,
        video_size: (u32, u32),
        scale: ScaleMode,
    ) {
        let (src, dst) = compute_scale_rects(
            video_size.0,
            video_size.1,
            self.target.0,
            self.target.1,
            scale,
        );
        let (tex_w, tex_h) = (self.source_size.0 as f32, self.source_size.1 as f32);
        let params = ShaderParams {
            uv_rect: [
                src.left as f32 / tex_w,
                src.top as f32 / tex_h,
                src.right as f32 / tex_w,
                src.bottom as f32 / tex_h,
            ],
            rows: yuv_to_rgb_rows(video_size.1 >= 720),
        };
        // SAFETY: `params` is a 64-byte POD matching the constant buffer's ByteWidth.
        unsafe {
            context.UpdateSubresource(&self.params, 0, None, (&raw const params).cast(), 0, 0);
        }
        self.viewport = D3D11_VIEWPORT {
            TopLeftX: dst.left as f32,
            TopLeftY: dst.top as f32,
            Width: dst.width().max(1) as f32,
            Height: dst.height().max(1) as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        self.clear_needed = dst.left > 0
            || dst.top > 0
            || dst.right < self.target.0 as i32
            || dst.bottom < self.target.1 as i32;
        self.configured = Some((scale, video_size, self.source_size));
    }

    fn plane_views(
        &mut self,
        device: &ID3D11Device,
        texture: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<[Option<ID3D11ShaderResourceView>; 2], WallpaperError> {
        let idx = slice as usize;
        if let Some(Some(views)) = self.views.get(idx) {
            return Ok(views.clone());
        }
        let views = [
            Some(create_plane_view(
                device,
                texture,
                slice,
                DXGI_FORMAT_R8_UNORM,
            )?),
            Some(create_plane_view(
                device,
                texture,
                slice,
                DXGI_FORMAT_R8G8_UNORM,
            )?),
        ];
        if self.views.len() <= idx {
            self.views.resize(idx + 1, None);
        }
        self.views[idx] = Some(views.clone());
        Ok(views)
    }
}

fn create_plane_view(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
    slice: u32,
    format: DXGI_FORMAT,
) -> Result<ID3D11ShaderResourceView, WallpaperError> {
    let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                FirstArraySlice: slice,
                ArraySize: 1,
            },
        },
    };
    let mut view: Option<ID3D11ShaderResourceView> = None;
    // SAFETY: R8 / R8G8 views select the luma / chroma plane of one NV12 array slice.
    unsafe { device.CreateShaderResourceView(texture, Some(&raw const desc), Some(&raw mut view)) }
        .map_err(|e| WallpaperError::win("CreateShaderResourceView(NV12 plane)", e))?;
    view.ok_or_else(|| WallpaperError::HardwareDecodeUnavailable("plane view is null".into()))
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob, WallpaperError> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: Compiles the static HLSL source; output blobs are owned COM objects.
    let res = unsafe {
        D3DCompile(
            SHADER_SRC.as_ptr().cast(),
            SHADER_SRC.len(),
            PCSTR::null(),
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &raw mut code,
            Some(&raw mut errors),
        )
    };
    if let Err(err) = res {
        let detail = errors
            .as_ref()
            .map_or_default(|b| String::from_utf8_lossy(blob_bytes(b)).into_owned());
        return Err(WallpaperError::HardwareDecodeUnavailable(format!(
            "D3DCompile failed: {err} {detail}"
        )));
    }
    code.ok_or_else(|| WallpaperError::HardwareDecodeUnavailable("D3DCompile returned null".into()))
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: The blob owns `GetBufferSize()` bytes at `GetBufferPointer()` for its whole lifetime.
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    }
}

#[cfg(test)]
mod tests {
    use super::yuv_to_rgb_rows;

    fn apply(rows: &[[f32; 4]; 3], y: u8, cb: u8, cr: u8) -> [f32; 3] {
        let yuv = [
            f32::from(y) / 255.0,
            f32::from(cb) / 255.0,
            f32::from(cr) / 255.0,
        ];
        rows.map(|r| r[0] * yuv[0] + r[1] * yuv[1] + r[2] * yuv[2] + r[3])
    }

    fn assert_rgb(actual: [f32; 3], expected: [f32; 3]) {
        for (a, e) in actual.iter().zip(expected) {
            assert!(
                (a - e).abs() < 0.01,
                "got {actual:?}, expected {expected:?}"
            );
        }
    }

    #[test]
    fn studio_range_white_and_black_map_to_full_range() {
        for bt709 in [true, false] {
            let rows = yuv_to_rgb_rows(bt709);
            assert_rgb(apply(&rows, 235, 128, 128), [1.0, 1.0, 1.0]);
            assert_rgb(apply(&rows, 16, 128, 128), [0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn bt709_primaries_decode_correctly() {
        let rows = yuv_to_rgb_rows(true);
        // Rec.709 studio-range 100% red / green / blue.
        assert_rgb(apply(&rows, 63, 102, 240), [1.0, 0.0, 0.0]);
        assert_rgb(apply(&rows, 173, 42, 26), [0.0, 1.0, 0.0]);
        assert_rgb(apply(&rows, 32, 240, 118), [0.0, 0.0, 1.0]);
    }
}
