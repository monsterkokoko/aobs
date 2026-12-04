//! Spoiler-cloud effect: a gray-white, Telegram-like dust mist drawn in a
//! single full-screen fragment shader, plus a spring that drives the reveal.
//!
//! The shader exists twice: `spoiler.wgsl` (wgpu renderer, demo) and the
//! tray app's `spoiler.hlsl` (D3D11). Both read the same uniform block that
//! [`uniforms`] packs — keep them in sync.

/// Colours of the effect, in sRGB (0..1). Converted to linear on upload when
/// the target is sRGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub base: [f32; 3],
    pub cloud: [f32; 3],
    pub particle: [f32; 3],
    pub tint: [f32; 3],
    pub tint_amount: f32,
}

const fn hex(rgb: u32) -> [f32; 3] {
    [
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
    ]
}

impl Palette {
    /// Pure graphite: gray mist, white dust.
    pub const GRAPHITE: Palette = Palette {
        base: hex(0x26272b),
        cloud: hex(0x7c7e86),
        particle: hex(0xf5f5f7),
        tint: hex(0x8d8da0),
        tint_amount: 0.0,
    };
    /// Default: graphite with a breath of cool lavender.
    pub const MIST: Palette = Palette {
        base: hex(0x25252c),
        cloud: hex(0x75747f),
        particle: hex(0xf7f5ff),
        tint: hex(0x9d8ff0),
        tint_amount: 0.16,
    };
    /// More noticeable violet.
    pub const LAVENDER: Palette = Palette {
        base: hex(0x26222f),
        cloud: hex(0x7c7394),
        particle: hex(0xfbf7ff),
        tint: hex(0xa88cff),
        tint_amount: 0.4,
    };

    pub fn lerp(&self, o: &Palette, t: f32) -> Palette {
        let l3 = |a: [f32; 3], b: [f32; 3]| {
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
        };
        Palette {
            base: l3(self.base, o.base),
            cloud: l3(self.cloud, o.cloud),
            particle: l3(self.particle, o.particle),
            tint: l3(self.tint, o.tint),
            tint_amount: self.tint_amount + (o.tint_amount - self.tint_amount) * t,
        }
    }
}

impl Default for Palette {
    fn default() -> Self {
        Palette::MIST
    }
}

/// Per-frame inputs.
#[derive(Clone, Copy, Debug)]
pub struct FrameParams {
    /// Target size in physical pixels.
    pub size: [f32; 2],
    /// Seconds since start.
    pub time: f32,
    /// DPI scale factor (1.0 = 96 dpi).
    pub scale: f32,
    /// 0 = fully covered, 1 = fully revealed.
    pub reveal: f32,
    /// Where the reveal starts, physical pixels.
    pub origin: [f32; 2],
    /// Draw a fake chat UI under the mist (demo only).
    pub demo_content: bool,
    pub palette: Palette,
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The shader's uniform block: six float4s (96 bytes).
pub fn uniforms(p: &FrameParams, linear_output: bool) -> [[f32; 4]; 6] {
    let conv = |c: [f32; 3], w: f32| -> [f32; 4] {
        if linear_output {
            [srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2]), w]
        } else {
            [c[0], c[1], c[2], w]
        }
    };
    [
        [p.size[0], p.size[1], p.time, p.scale],
        [p.reveal.clamp(0.0, 1.0), if p.demo_content { 1.0 } else { 0.0 }, p.origin[0], p.origin[1]],
        conv(p.palette.base, 1.0),
        conv(p.palette.cloud, 1.0),
        conv(p.palette.particle, 1.0),
        conv(p.palette.tint, p.palette.tint_amount),
    ]
}

#[cfg(feature = "wgpu")]
mod renderer {
    use super::{uniforms, FrameParams};

    pub struct SpoilerRenderer {
        pipeline: wgpu::RenderPipeline,
        buffer: wgpu::Buffer,
        bind_group: wgpu::BindGroup,
        linear_output: bool,
    }

    impl SpoilerRenderer {
        pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("spoiler"),
                source: wgpu::ShaderSource::Wgsl(include_str!("spoiler.wgsl").into()),
            });

            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("spoiler uniforms"),
                size: std::mem::size_of::<[[f32; 4]; 6]>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });

            let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("spoiler bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("spoiler bg"),
                layout: &bgl,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
            });

            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("spoiler layout"),
                bind_group_layouts: &[&bgl],
                push_constant_ranges: &[],
            });

            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("spoiler pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview: None,
                cache: None,
            });

            Self { pipeline, buffer, bind_group, linear_output: format.is_srgb() }
        }

        /// Upload this frame's parameters. Call before `draw`.
        pub fn prepare(&self, queue: &wgpu::Queue, p: &FrameParams) {
            let u = uniforms(p, self.linear_output);
            queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&u));
        }

        pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(feature = "wgpu")]
pub use renderer::SpoilerRenderer;

/// Critically damped spring (no overshoot), integrated analytically so it is
/// stable at any frame rate and can be retargeted mid-flight.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    /// Stiffness as angular frequency; ~4-8 feels natural.
    pub omega: f32,
}

impl Spring {
    pub fn new(value: f32, omega: f32) -> Self {
        Self { value, velocity: 0.0, target: value, omega }
    }

    /// Retarget, adding an initial kick so the motion starts with energy
    /// (like a burst) instead of easing in from rest.
    pub fn set_target(&mut self, target: f32, kick: f32) {
        let dir = (target - self.value).signum();
        self.target = target;
        self.velocity += dir * kick;
    }

    pub fn step(&mut self, dt: f32) {
        let w = self.omega;
        let x = self.value - self.target;
        let e = (-w * dt).exp();
        let c = self.velocity + w * x;
        self.value = self.target + (x + c * dt) * e;
        self.velocity = (self.velocity - w * c * dt) * e;
        if (self.value - self.target).abs() < 1e-4 && self.velocity.abs() < 1e-3 {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    pub fn is_settled(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }
}
