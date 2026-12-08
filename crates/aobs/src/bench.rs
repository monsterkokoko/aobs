//! `aobs --bench-veil <dir> [baseline.hlsl]`: draws a 1920x1080 veil
//! offscreen (never on screen), times it on the GPU with timestamp queries
//! and saves a frame of each variant as PNG to compare them by eye.
//!   full   — whole mist per pixel (the previews' path)
//!   cloud  — low-res mist texture + full-size dust (the veils' path)
//!   base   — `ps_main` of another HLSL file, per pixel (e.g. an old version)

use std::path::Path;

use aobs_spoiler::{uniforms, FrameParams, Palette};
use windows::core::s;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11ClassLinkage, ID3D11Query, ID3D11RenderTargetView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET,
    D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_QUERY_DATA_TIMESTAMP_DISJOINT,
    D3D11_QUERY_DESC, D3D11_QUERY_TIMESTAMP, D3D11_QUERY_TIMESTAMP_DISJOINT, D3D11_RENDER_TARGET_VIEW_DESC,
    D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2D, D3D11_TEX2D_RTV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_SAMPLE_DESC,
};

use crate::gpu::{self, Gpu, Passes};

const W: u32 = 1920;
const H: u32 = 1080;
const FRAMES: u32 = 120;

pub fn run(dir: &Path, baseline: Option<&Path>) {
    let _ = std::fs::create_dir_all(dir);
    let Some(gpu) = Gpu::new() else { return eprintln!("no gpu") };
    let (tex, rtv) = target(&gpu).expect("target");

    let mut variants: Vec<(&str, Gpu, bool)> = Vec::new();
    if let Some(path) = baseline {
        let src = std::fs::read_to_string(path).expect("baseline hlsl");
        let code = gpu::compile_src(&src, s!("ps_main"), s!("ps_4_0")).expect("baseline compiles");
        let mut ps = None;
        unsafe {
            gpu.device
                .CreatePixelShader(gpu::blob_bytes(&code), None::<&ID3D11ClassLinkage>, Some(&mut ps))
                .expect("baseline ps");
        }
        let mut g = gpu.clone();
        g.ps = ps.unwrap();
        variants.push(("base", g, false));
    }
    variants.push(("full", gpu.clone(), false));
    variants.push(("cloud", gpu.clone(), true));

    for (name, g, use_cloud) in &variants {
        let mut cloud = Passes::default();
        let frame = |cloud: &mut Passes, t: f32, reveal: f32| {
            let u = uniforms(
                &FrameParams {
                    size: [W as f32, H as f32],
                    time: t,
                    scale: 1.0,
                    reveal,
                    origin: [W as f32 * 0.5, H as f32 * 0.5],
                    demo_content: false,
                    palette: Palette::default(),
                },
                true,
            );
            g.draw(&rtv, (W, H), if *use_cloud { Some(cloud) } else { None }, &u, (37, 21));
        };
        for i in 0..10 {
            frame(&mut cloud, i as f32 * 0.04, 0.0);
        }
        let ms = time_gpu(g, || {
            for i in 0..FRAMES {
                frame(&mut cloud, 1.0 + i as f32 / 24.0, 0.0);
            }
        });
        let ms_rev = time_gpu(g, || {
            for i in 0..FRAMES {
                frame(&mut cloud, 1.0 + i as f32 / 24.0, 0.35);
            }
        });
        println!(
            "{name:>6}: {:.3} ms/frame covered, {:.3} ms/frame revealing",
            ms / FRAMES as f64,
            ms_rev / FRAMES as f64
        );
        for (tag, reveal) in [("covered", 0.0), ("reveal", 0.35)] {
            frame(&mut cloud, 7.3, reveal);
            let path = dir.join(format!("{name}-{tag}.png"));
            save(g, &tex, &path);
        }
        // AOBS_BENCH_FILM=<frames>: the veils' path at 15 fps, for a GIF.
        if *use_cloud {
            let n = std::env::var("AOBS_BENCH_FILM").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            for i in 0..n {
                frame(&mut cloud, 7.3 + i as f32 / 15.0, 0.0);
                save(g, &tex, &dir.join(format!("film-{i:03}.png")));
            }
        }
    }
}

fn target(gpu: &Gpu) -> Option<(ID3D11Texture2D, ID3D11RenderTargetView)> {
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: W,
            Height: H,
            MipLevels: 1,
            ArraySize: 1,
            // Typeless, as a flip swapchain buffer effectively is: allows the sRGB view.
            Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
        let tex: ID3D11Texture2D = tex?;
        // Same sRGB view the veils' swapchains get.
        let rdesc = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
        };
        let mut rtv = None;
        gpu.device.CreateRenderTargetView(&tex, Some(&rdesc), Some(&mut rtv)).ok()?;
        Some((tex, rtv?))
    }
}

fn query(gpu: &Gpu, kind: windows::Win32::Graphics::Direct3D11::D3D11_QUERY) -> ID3D11Query {
    let mut q = None;
    unsafe { gpu.device.CreateQuery(&D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 }, Some(&mut q)).unwrap() };
    q.unwrap()
}

/// GPU time of whatever `f` submits, in ms.
fn time_gpu(gpu: &Gpu, f: impl FnOnce()) -> f64 {
    let disjoint = query(gpu, D3D11_QUERY_TIMESTAMP_DISJOINT);
    let (t0, t1) = (query(gpu, D3D11_QUERY_TIMESTAMP), query(gpu, D3D11_QUERY_TIMESTAMP));
    unsafe {
        let ctx = &gpu.ctx;
        ctx.Begin(&disjoint);
        ctx.End(&t0);
        f();
        ctx.End(&t1);
        ctx.End(&disjoint);
        let mut dj = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
        let size = std::mem::size_of_val(&dj) as u32;
        ctx.Flush();
        // GetData reports "not ready" as S_FALSE (Ok here): wait for the data itself.
        while dj.Frequency == 0 {
            let _ = ctx.GetData(&disjoint, Some(&mut dj as *mut _ as *mut _), size, 0);
            std::thread::yield_now();
        }
        let (mut a, mut b) = (0u64, 0u64);
        while a == 0 || b == 0 {
            let _ = ctx.GetData(&t0, Some(&mut a as *mut _ as *mut _), 8, 0);
            let _ = ctx.GetData(&t1, Some(&mut b as *mut _ as *mut _), 8, 0);
            std::thread::yield_now();
        }
        if dj.Disjoint.as_bool() {
            eprintln!("(timestamps disjoint, result unreliable)");
        }
        (b - a) as f64 * 1000.0 / dj.Frequency as f64
    }
}

/// Composite over a dark background and write a PNG.
fn save(gpu: &Gpu, tex: &ID3D11Texture2D, path: &Path) {
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: W,
            Height: H,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging: Option<ID3D11Texture2D> = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap();
        let staging = staging.unwrap();
        gpu.ctx.CopyResource(&staging, tex);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
        let mut rgba = Vec::with_capacity((W * H * 4) as usize);
        let bg = 28.0f32;
        for y in 0..H as usize {
            let row = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), W as usize * 4);
            for px in row.chunks_exact(4) {
                let a = px[3] as f32 / 255.0;
                let c = |v: u8| (v as f32 + bg * (1.0 - a)).min(255.0) as u8;
                rgba.extend_from_slice(&[c(px[2]), c(px[1]), c(px[0]), 255]);
            }
        }
        gpu.ctx.Unmap(&staging, 0);
        std::fs::write(path, crate::ui::snapshot::png(W, H, &rgba)).unwrap();
        println!("{}", path.display());
    }
}
