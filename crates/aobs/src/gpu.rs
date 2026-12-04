//! Direct3D 11 + DirectComposition. One small device for all veils; each veil
//! is a premultiplied-alpha composition swapchain, which gives the window real
//! per-pixel transparency (so the mist can blow away).
//!
//! D3D11 rather than wgpu/DX12: on DX12 the driver pulls in its DXIL compiler
//! and big heaps (~140 MB measured); D3D11 is far lighter for one shader.
//!
//! A veil frame is three passes (see spoiler.hlsl), each far cheaper than
//! evaluating everything per pixel (11.4 -> ~1 ms at 1080p on an iGPU):
//!   1. the mist field, a few px per texel (it is smooth),
//!   2. the dust, one tiny instanced quad per dot, summed into a texture,
//!   3. full size: sample both, shade, add the reveal.

use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, ID3DInclude, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11BlendState, ID3D11Buffer, ID3D11ClassLinkage, ID3D11DepthStencilView, ID3D11Device,
    ID3D11DeviceContext, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER,
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
    D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_NEVER, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC, D3D11_RENDER_TARGET_VIEW_DESC,
    D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2D, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
    D3D11_TEX2D_RTV, D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16_FLOAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

use crate::win::{self, Hwnd};

const HLSL: &str = include_str!("spoiler.hlsl");

pub fn blob_bytes(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

/// Size of the shader's constant buffer, in float4s.
pub const CB_LEN: usize = 12;

pub struct Bytecode {
    pub vs: Vec<u8>,
    /// The full-size pass (the whole veil per pixel unless given the textures).
    pub ps: Vec<u8>,
    ps_cloud: Vec<u8>,
    vs_dust: Vec<u8>,
    ps_dust: Vec<u8>,
}

/// Compiled shaders, shared by the veils and the settings window's previews
/// (compiling takes a while; do it once per process).
static BYTECODE: std::sync::OnceLock<Option<Bytecode>> = std::sync::OnceLock::new();

pub fn bytecode() -> Option<&'static Bytecode> {
    BYTECODE
        .get_or_init(|| {
            let c = |entry, target| compile(entry, target).map(|b| blob_bytes(&b).to_vec());
            Some(Bytecode {
                vs: c(s!("vs_main"), s!("vs_4_0"))?,
                ps: c(s!("ps_main"), s!("ps_4_0"))?,
                ps_cloud: c(s!("ps_cloud"), s!("ps_4_0"))?,
                vs_dust: c(s!("vs_dust"), s!("vs_4_0"))?,
                ps_dust: c(s!("ps_dust"), s!("ps_4_0"))?,
            })
        })
        .as_ref()
}

/// Already compiled (never blocks).
pub fn bytecode_ready() -> bool {
    BYTECODE.get().is_some()
}

fn compile(entry: PCSTR, target: PCSTR) -> Option<ID3DBlob> {
    compile_src(HLSL, entry, target)
}

pub fn compile_src(src: &str, entry: PCSTR, target: PCSTR) -> Option<ID3DBlob> {
    unsafe {
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        let r = D3DCompile(
            src.as_ptr() as *const _,
            src.len(),
            s!("spoiler.hlsl"),
            None,
            None::<&ID3DInclude>,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        );
        if r.is_err() {
            if let Some(e) = errors {
                eprintln!("aobs: shader error: {}", String::from_utf8_lossy(blob_bytes(&e)));
            }
            return None;
        }
        code
    }
}

#[derive(Clone)]
pub struct Gpu {
    vs: ID3D11VertexShader,
    pub(crate) ps: ID3D11PixelShader,
    ps_cloud: ID3D11PixelShader,
    vs_dust: ID3D11VertexShader,
    ps_dust: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    additive: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    cbuf: ID3D11Buffer,
    dcomp: IDCompositionDevice,
    factory: IDXGIFactory2,
    pub(crate) ctx: ID3D11DeviceContext,
    pub(crate) device: ID3D11Device,
}

impl Gpu {
    pub fn new() -> Option<Self> {
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            let mut ctx: Option<ID3D11DeviceContext> = None;
            let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
            .map_err(|e| eprintln!("aobs: D3D11CreateDevice: {e}"))
            .ok()?;
            let device = device?;
            let ctx = ctx?;
            let dxgi: IDXGIDevice = device.cast().ok()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter().ok()?.GetParent().ok()?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi).ok()?;

            let code = bytecode()?;
            let vshader = |b: &[u8]| {
                let mut v = None;
                device.CreateVertexShader(b, None::<&ID3D11ClassLinkage>, Some(&mut v)).ok()?;
                v
            };
            let pshader = |b: &[u8]| {
                let mut p = None;
                device.CreatePixelShader(b, None::<&ID3D11ClassLinkage>, Some(&mut p)).ok()?;
                p
            };

            let sdesc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut sampler = None;
            device.CreateSamplerState(&sdesc, Some(&mut sampler)).ok()?;

            let mut bdesc = D3D11_BLEND_DESC::default();
            bdesc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_ONE,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut additive = None;
            device.CreateBlendState(&bdesc, Some(&mut additive)).ok()?;

            // The dust quads' winding follows the flow: draw both sides.
            let rdesc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            };
            let mut raster = None;
            device.CreateRasterizerState(&rdesc, Some(&mut raster)).ok()?;

            let desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<[[f32; 4]; CB_LEN]>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut cbuf = None;
            device.CreateBuffer(&desc, None, Some(&mut cbuf)).ok()?;

            Some(Self {
                vs: vshader(&code.vs)?,
                ps: pshader(&code.ps)?,
                ps_cloud: pshader(&code.ps_cloud)?,
                vs_dust: vshader(&code.vs_dust)?,
                ps_dust: pshader(&code.ps_dust)?,
                sampler: sampler?,
                additive: additive?,
                raster: raster?,
                cbuf: cbuf?,
                dcomp,
                factory,
                ctx,
                device,
            })
        }
    }
}

/// An offscreen texture a pass renders into and a later one reads.
pub(crate) struct RenderTex {
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
    size: (u32, u32),
}

impl RenderTex {
    fn new(gpu: &Gpu, size: (u32, u32), format: DXGI_FORMAT) -> Option<Self> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex: Option<ID3D11Texture2D> = None;
            gpu.device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
            let tex = tex?;
            let mut rtv = None;
            gpu.device.CreateRenderTargetView(&tex, None, Some(&mut rtv)).ok()?;
            let mut srv = None;
            gpu.device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
            Some(Self { rtv: rtv?, srv: srv?, size })
        }
    }

    /// At least `need` px. Kept while it fits without wasting much, else
    /// made anew rounded up to `step`, so a window being resized doesn't
    /// reallocate every frame. Passes draw into its top-left `need` px.
    fn ensure<'a>(
        slot: &'a mut Option<Self>,
        gpu: &Gpu,
        need: (u32, u32),
        step: u32,
        format: DXGI_FORMAT,
    ) -> Option<&'a Self> {
        let fits = |have: u32, need: u32| have >= need && have <= need + 2 * step;
        if !slot.as_ref().is_some_and(|t| fits(t.size.0, need.0) && fits(t.size.1, need.1)) {
            *slot = None; // free the old one first
            *slot = Self::new(gpu, (need.0.next_multiple_of(step), need.1.next_multiple_of(step)), format);
        }
        slot.as_ref()
    }
}

/// A veil's intermediate textures (see the module docs).
#[derive(Default)]
pub(crate) struct Passes {
    cloud: Option<RenderTex>,
    dust: Option<RenderTex>,
}

/// Screen px per mist texel at `dpi` scale. The mist's finest detail is
/// ~40 px across at 100%, so 4 px loses nothing visible and costs 1/16.
fn cloud_cell(dpi: f32) -> i32 {
    ((4.0 * dpi).round() as i32).clamp(2, 8)
}

/// Dust layers as in spoiler.hlsl: cell size and field scale + offset.
const DUST_CELL: [f32; 3] = [6.0, 9.0, 14.0];
const DUST_SCALE: [f32; 3] = [1.0, 0.98, 0.95];
const DUST_OFFSET: [[f32; 2]; 3] = [[0.0, 0.0], [37.0, 11.0], [-13.0, 53.0]];

/// Per layer: the dust cells whose dots can show in the window at `world`,
/// `size` — as the shader's `dust` constants — and the total dot count.
fn dust_cells(world: (i32, i32), size: (u32, u32), dpi: f32) -> ([[f32; 4]; 3], u32) {
    // How far the flow can carry a dot from its field position (|r - 0.47| * 90 px).
    let margin = dpi * 48.0;
    let lo = [world.0 as f32 - margin, world.1 as f32 - margin];
    let hi = [world.0 as f32 + size.0 as f32 + margin, world.1 as f32 + size.1 as f32 + margin];
    let mut out = [[0.0f32; 4]; 3];
    let mut total = 0u32;
    for l in 0..3 {
        let cell = DUST_CELL[l] * dpi;
        let g = |q: f32, axis: usize| (q * DUST_SCALE[l] + DUST_OFFSET[l][axis] * dpi) / cell;
        // A dot strays < 1 cell from its cell: one more cell on each side.
        let (x0, x1) = (g(lo[0], 0).floor() - 1.0, g(hi[0], 0).ceil() + 1.0);
        let (y0, y1) = (g(lo[1], 1).floor() - 1.0, g(hi[1], 1).ceil() + 1.0);
        let cols = (x1 - x0) as u32;
        total += cols * (y1 - y0) as u32;
        out[l] = [x0, y0, cols as f32, total as f32];
    }
    (out, total)
}

pub struct VeilSurface {
    rtv: Option<ID3D11RenderTargetView>,
    passes: Passes,
    /// Performance mode: the flat colour last presented and at what size.
    /// While it still holds, a frame costs nothing (no draw, no present).
    solid: Option<([f32; 4], u32, u32)>,
    swapchain: IDXGISwapChain1,
    _visual: IDCompositionVisual,
    _target: IDCompositionTarget,
    pub width: u32,
    pub height: u32,
}

impl VeilSurface {
    pub fn new(gpu: &Gpu, hwnd: Hwnd, w: u32, h: u32) -> Option<Self> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swapchain = gpu.factory.CreateSwapChainForComposition(&gpu.device, &desc, None).ok()?;
            let target = gpu.dcomp.CreateTargetForHwnd(win::h(hwnd), true).ok()?;
            let visual = gpu.dcomp.CreateVisual().ok()?;
            visual.SetContent(&swapchain).ok()?;
            target.SetRoot(&visual).ok()?;
            gpu.dcomp.Commit().ok()?;
            Some(Self { rtv: None, passes: Passes::default(), solid: None, swapchain, _visual: visual, _target: target, width: w, height: h })
        }
    }

    pub fn resize(&mut self, gpu: &Gpu, w: u32, h: u32) {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == (self.width, self.height) {
            return;
        }
        self.rtv = None;
        unsafe {
            gpu.ctx.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
            gpu.ctx.Flush();
            if self.swapchain.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).is_ok() {
                self.width = w;
                self.height = h;
            }
        }
    }

    fn rtv(&mut self, gpu: &Gpu) -> Option<ID3D11RenderTargetView> {
        if self.rtv.is_none() {
            unsafe {
                let tex: ID3D11Texture2D = self.swapchain.GetBuffer(0).ok()?;
                // sRGB view on a UNORM flip-model buffer: blend in linear space.
                let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
                    ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
                };
                let mut rtv = None;
                gpu.device.CreateRenderTargetView(&tex, Some(&desc), Some(&mut rtv)).ok()?;
                self.rtv = rtv;
            }
        }
        self.rtv.clone()
    }

    /// Draw one frame and present it. Returns true when a frame was shown.
    /// `world` = the veil window's top-left on screen (physical px): the mist
    /// is drawn in screen space so neighbouring veils match seamlessly.
    pub fn render(&mut self, gpu: &Gpu, uniforms: &[[f32; 4]; 6], world: (i32, i32)) -> bool {
        let Some(rtv) = self.rtv(gpu) else { return false };
        self.solid = None;
        gpu.draw(&rtv, (self.width, self.height), Some(&mut self.passes), uniforms, world);
        // Sync interval 0: never park the UI thread waiting for vsync;
        // the compositor still shows frames tear-free.
        unsafe { self.swapchain.Present(0, DXGI_PRESENT(0)).is_ok() }
    }

    /// Performance mode: fill with one premultiplied colour (black veil).
    /// Drawn and presented only when the colour or size changed — the
    /// compositor keeps showing the last frame, so a still veil is free.
    /// Also frees the mist's intermediate textures.
    pub fn render_solid(&mut self, gpu: &Gpu, rgba: [f32; 4]) -> bool {
        if self.solid == Some((rgba, self.width, self.height)) {
            return true;
        }
        let Some(rtv) = self.rtv(gpu) else { return false };
        self.passes = Passes::default();
        unsafe {
            gpu.ctx.ClearRenderTargetView(&rtv, &rgba);
            if self.swapchain.Present(0, DXGI_PRESENT(0)).is_err() {
                return false;
            }
        }
        self.solid = Some((rgba, self.width, self.height));
        true
    }
}

impl Gpu {
    /// One veil frame into `rtv` (`size` px). With `passes`, the three-pass
    /// path (its textures are kept sized there); without, the pixel shader
    /// computes everything per pixel.
    pub(crate) fn draw(
        &self,
        rtv: &ID3D11RenderTargetView,
        size: (u32, u32),
        passes: Option<&mut Passes>,
        uniforms: &[[f32; 4]; 6],
        world: (i32, i32),
    ) {
        let dpi = uniforms[0][3];
        let mut cb = [[0.0f32; 4]; CB_LEN];
        cb[..6].copy_from_slice(uniforms);
        cb[6] = [world.0 as f32, world.1 as f32, 0.0, 0.0];

        // Mist texture grid, aligned to screen multiples of `cell` so the
        // veils of neighbouring windows sample identical values (no seam).
        let cell = cloud_cell(dpi);
        // One texel of margin on every side, so edge pixels interpolate too.
        let origin = ((world.0.div_euclid(cell) - 1) * cell, (world.1.div_euclid(cell) - 1) * cell);
        let cloud_size = (size.0.div_ceil(cell as u32) + 3, size.1.div_ceil(cell as u32) + 3);
        let (dust_cb, dots) = dust_cells(world, size, dpi);
        let mut texs = None;
        if let Some(p) = passes {
            let cloud = RenderTex::ensure(&mut p.cloud, self, cloud_size, 16, DXGI_FORMAT_R16G16B16A16_FLOAT);
            let dust = RenderTex::ensure(&mut p.dust, self, size, 64, DXGI_FORMAT_R16_FLOAT);
            if let (Some(c), Some(d)) = (cloud, dust) {
                let cf = cell as f32;
                cb[7] = [origin.0 as f32, origin.1 as f32, cf, 0.0];
                cb[8] = [1.0 / (cf * c.size.0 as f32), 1.0 / (cf * c.size.1 as f32), 0.0, 0.0];
                cb[9..12].copy_from_slice(&dust_cb);
                texs = Some((c, d));
            }
        }

        unsafe {
            let ctx = &self.ctx;
            ctx.UpdateSubresource(&self.cbuf, 0, None, cb.as_ptr() as *const _, 0, 0);
            let cbufs = [Some(self.cbuf.clone())];
            let samplers = [Some(self.sampler.clone())];
            ctx.VSSetConstantBuffers(0, Some(&cbufs));
            ctx.PSSetConstantBuffers(0, Some(&cbufs));
            ctx.VSSetSamplers(0, Some(&samplers));
            ctx.PSSetSamplers(0, Some(&samplers));
            ctx.RSSetState(&self.raster);
            let viewport = |(w, h): (u32, u32)| D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: w as f32,
                Height: h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let target = |rtv: &ID3D11RenderTargetView| {
                ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None::<&ID3D11DepthStencilView>)
            };

            if let Some((cloud, dust)) = texs {
                // Last frame's inputs become outputs: unbind them first.
                ctx.VSSetShaderResources(0, Some(&[None]));
                ctx.PSSetShaderResources(0, Some(&[None, None]));

                // 1. Mist field, low-res.
                target(&cloud.rtv);
                ctx.RSSetViewports(Some(&[viewport(cloud.size)]));
                ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, 0xffff_ffff);
                ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.VSSetShader(&self.vs, None);
                ctx.PSSetShader(&self.ps_cloud, None);
                ctx.Draw(3, 0);

                // 2. Dust: a quad per dot (placed by the mist's flow), summed.
                target(&dust.rtv);
                ctx.ClearRenderTargetView(&dust.rtv, &[0.0; 4]);
                ctx.RSSetViewports(Some(&[viewport(size)]));
                ctx.OMSetBlendState(&self.additive, None, 0xffff_ffff);
                ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
                ctx.VSSetShader(&self.vs_dust, None);
                ctx.VSSetShaderResources(0, Some(&[Some(cloud.srv.clone())]));
                ctx.PSSetShader(&self.ps_dust, None);
                if dots > 0 {
                    ctx.DrawInstanced(4, dots, 0, 0);
                }

                // 3. Full size: shade from both.
                target(rtv);
                ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, 0xffff_ffff);
                ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.VSSetShader(&self.vs, None);
                ctx.PSSetShader(&self.ps, None);
                ctx.PSSetShaderResources(0, Some(&[Some(cloud.srv.clone()), Some(dust.srv.clone())]));
                ctx.Draw(3, 0);
            } else {
                target(rtv);
                ctx.RSSetViewports(Some(&[viewport(size)]));
                ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, 0xffff_ffff);
                ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.VSSetShader(&self.vs, None);
                ctx.PSSetShader(&self.ps, None);
                // The pixel shader writes every pixel, alpha included: no clear.
                ctx.Draw(3, 0);
            }
        }
    }
}
