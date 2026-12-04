//! Interactive spoiler demo.
//!   Click        — blow the mist away from the cursor / gather it back
//!   Space        — same, from the centre
//!   1 / 2 / 3    — graphite / mist (default) / lavender palette
//!   Esc          — quit

use std::sync::Arc;
use std::time::{Duration, Instant};

use aobs_spoiler::{FrameParams, Palette, Spring, SpoilerRenderer};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

const FRAME: Duration = Duration::from_micros(16_667);

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: SpoilerRenderer,
}

impl Gfx {
    async fn new(window: Arc<Window>) -> Self {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..Default::default()
        });
        let surface = instance.create_surface(window.clone()).expect("create surface");
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .expect("no GPU adapter");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("aobs"),
                required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            })
            .await
            .expect("request device");

        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        let renderer = SpoilerRenderer::new(&device, format);
        Self { window, surface, device, queue, config, renderer }
    }

    fn resize(&mut self, w: u32, h: u32) {
        if w > 0 && h > 0 {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&self.device, &self.config);
        }
    }
}

struct App {
    gfx: Option<Gfx>,
    start: Instant,
    last: Instant,
    next_frame: Instant,
    reveal: Spring,
    origin: [f32; 2],
    cursor: [f32; 2],
    palette: Palette,
    palette_target: Palette,
}

impl App {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            gfx: None,
            start: now,
            last: now,
            next_frame: now,
            reveal: Spring::new(0.0, 4.0),
            origin: [0.0, 0.0],
            cursor: [0.0, 0.0],
            palette: Palette::MIST,
            palette_target: Palette::MIST,
        }
    }

    fn toggle(&mut self, at: [f32; 2]) {
        // Retarget from wherever we are: interruptible both ways.
        let revealing = self.reveal.target < 0.5;
        if revealing {
            self.origin = at;
            self.reveal.set_target(1.0, 1.3);
        } else {
            self.reveal.set_target(0.0, 0.5);
        }
    }

    fn center(&self) -> [f32; 2] {
        self.gfx
            .as_ref()
            .map(|g| [g.config.width as f32 * 0.5, g.config.height as f32 * 0.5])
            .unwrap_or([0.0, 0.0])
    }

    fn frame(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;
        self.reveal.step(dt);
        self.palette = self.palette.lerp(&self.palette_target, 1.0 - (-dt * 7.0).exp());

        let Some(gfx) = self.gfx.as_mut() else { return };
        let frame = match gfx.surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                gfx.surface.configure(&gfx.device, &gfx.config);
                return;
            }
            Err(e) => {
                eprintln!("surface error: {e:?}");
                return;
            }
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());

        gfx.renderer.prepare(
            &gfx.queue,
            &FrameParams {
                size: [gfx.config.width as f32, gfx.config.height as f32],
                time: (now - self.start).as_secs_f32(),
                scale: gfx.window.scale_factor() as f32,
                reveal: self.reveal.value,
                origin: self.origin,
                demo_content: true,
                palette: self.palette,
            },
        );

        let mut enc = gfx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spoiler pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            gfx.renderer.draw(&mut pass);
        }
        gfx.queue.submit([enc.finish()]);
        gfx.window.pre_present_notify();
        frame.present();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("aobs — спойлер  ·  клик: развеять/собрать  ·  1/2/3: палитра")
            .with_inner_size(LogicalSize::new(980.0, 640.0))
            .with_min_inner_size(LogicalSize::new(320.0, 240.0));
        let window = Arc::new(el.create_window(attrs).expect("create window"));
        self.gfx = Some(pollster::block_on(Gfx::new(window)));
        self.origin = self.center();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                if let Some(g) = self.gfx.as_mut() {
                    g.resize(size.width, size.height);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = [position.x as f32, position.y as f32];
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                self.toggle(self.cursor);
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => el.exit(),
                    Key::Named(NamedKey::Space) => {
                        let c = self.center();
                        self.toggle(c);
                    }
                    Key::Character(ref c) => match c.as_str() {
                        "1" => self.palette_target = Palette::GRAPHITE,
                        "2" => self.palette_target = Palette::MIST,
                        "3" => self.palette_target = Palette::LAVENDER,
                        _ => {}
                    },
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => self.frame(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_frame {
            self.next_frame = now + FRAME;
            if let Some(g) = &self.gfx {
                g.window.request_redraw();
            }
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }
}

fn main() {
    let el = EventLoop::new().expect("event loop");
    let mut app = App::new();
    el.run_app(&mut app).expect("run");
}
