//! Live veil thumbnails for the settings window: the real spoiler shader,
//! rendered on the UI's own D3D11 device into small textures that Direct2D
//! draws like any other bitmap.

use std::mem::ManuallyDrop;

use aobs_spoiler::{uniforms, FrameParams, Palette};
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11BlendState, ID3D11Buffer, ID3D11ClassLinkage, ID3D11DepthStencilState, ID3D11DepthStencilView,
    ID3D11DeviceContext, ID3D11GeometryShader, ID3D11InputLayout, ID3D11PixelShader, ID3D11RasterizerState,
    ID3D11RenderTargetView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER,
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGISurface;

use super::gfx::Gfx;

/// Mist zoom: a thumbnail is a few times smaller than a window, so show the
/// clouds at a matching size instead of one flat patch of them.
const ZOOM: f32 = 0.42;

struct Tile {
    rtv: ID3D11RenderTargetView,
    bmp: ID2D1Bitmap1,
    size: (u32, u32),
    /// Parameters of the frame in the texture (skip identical redraws).
    drawn: Option<(f32, f32)>,
}

pub struct VeilPreview {
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cbuf: ID3D11Buffer,
    tiles: Vec<Option<Tile>>,
}

impl VeilPreview {
    /// None until the shader is compiled (see `gpu::bytecode`) or on failure.
    pub fn new(g: &Gfx) -> Option<Self> {
        let code = crate::gpu::bytecode()?;
        unsafe {
            let d = &g.d3d;
            let ctx = d.GetImmediateContext().ok()?;
            let mut vs = None;
            d.CreateVertexShader(&code.vs, None::<&ID3D11ClassLinkage>, Some(&mut vs)).ok()?;
            let mut ps = None;
            d.CreatePixelShader(&code.ps, None::<&ID3D11ClassLinkage>, Some(&mut ps)).ok()?;
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<[[f32; 4]; crate::gpu::CB_LEN]>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut cbuf = None;
            d.CreateBuffer(&desc, None, Some(&mut cbuf)).ok()?;
            Some(Self { ctx, vs: vs?, ps: ps?, cbuf: cbuf?, tiles: Vec::new() })
        }
    }

    fn tile(&mut self, g: &Gfx, i: usize, size: (u32, u32)) -> Option<&mut Tile> {
        if self.tiles.len() <= i {
            self.tiles.resize_with(i + 1, || None);
        }
        if self.tiles[i].as_ref().map(|t| t.size) != Some(size) {
            self.tiles[i] = None;
            unsafe {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut tex: Option<ID3D11Texture2D> = None;
                g.d3d.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
                let tex = tex?;
                let mut rtv = None;
                g.d3d.CreateRenderTargetView(&tex, None, Some(&mut rtv)).ok()?;
                let surface: IDXGISurface = tex.cast().ok()?;
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: ManuallyDrop::new(None),
                };
                let bmp = g.ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props)).ok()?;
                self.tiles[i] = Some(Tile { rtv: rtv?, bmp, size, drawn: None });
            }
        }
        self.tiles[i].as_mut()
    }

    /// The veil at `time` in a `size` px texture (re-rendered only when
    /// something changed). Call outside of a Direct2D BeginDraw/EndDraw.
    /// `seed` shifts the pattern so neighbouring tiles differ.
    pub fn frame(
        &mut self,
        g: &Gfx,
        i: usize,
        size: (u32, u32),
        scale: f32,
        time: f32,
        seed: f32,
        palette: Palette,
    ) -> Option<ID2D1Bitmap1> {
        let (vs, ps, cbuf, ctx) = (self.vs.clone(), self.ps.clone(), self.cbuf.clone(), self.ctx.clone());
        let tile = self.tile(g, i, size)?;
        if tile.drawn != Some((time, scale)) {
            let (w, h) = (size.0 as f32, size.1 as f32);
            let u = uniforms(
                &FrameParams {
                    size: [w, h],
                    time,
                    scale,
                    reveal: 0.0,
                    origin: [w * 0.5, h * 0.5],
                    demo_content: false,
                    palette,
                },
                true,
            );
            // No mist texture (grid stays 0): thumbnails compute it per pixel.
            let mut cb = [[0.0f32; 4]; crate::gpu::CB_LEN];
            cb[..6].copy_from_slice(&u);
            cb[6] = [seed, seed * 0.37, 1.0, ZOOM];
            unsafe {
                ctx.UpdateSubresource(&cbuf, 0, None, cb.as_ptr() as *const _, 0, 0);
                // Direct2D shares this context: set every stage we rely on.
                ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
                ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.VSSetShader(&vs, None);
                ctx.GSSetShader(None::<&ID3D11GeometryShader>, None);
                ctx.PSSetShader(&ps, None);
                ctx.PSSetConstantBuffers(0, Some(&[Some(cbuf.clone())]));
                ctx.RSSetState(None::<&ID3D11RasterizerState>);
                ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, 0xffff_ffff);
                ctx.OMSetDepthStencilState(None::<&ID3D11DepthStencilState>, 0);
                ctx.OMSetRenderTargets(Some(&[Some(tile.rtv.clone())]), None::<&ID3D11DepthStencilView>);
                ctx.ClearRenderTargetView(&tile.rtv, &[0.0; 4]);
                ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: w,
                    Height: h,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                }]));
                ctx.Draw(3, 0);
                ctx.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
            }
            tile.drawn = Some((time, scale));
        }
        Some(tile.bmp.clone())
    }
}
