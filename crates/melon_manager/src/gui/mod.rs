//! The "MelonEngine Projects" window: winit + wgpu surface + the editor's egui host.

mod build_view;
mod list_view;
mod new_dialog;
mod state;

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use melon_editor::EditorOverlay;
use melon_editor::theme::sizes;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

pub use state::{Action, ManagerState, View};

struct Gfx {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    overlay: EditorOverlay,
}

struct App {
    state: ManagerState,
    window: Option<Arc<Window>>,
    gfx: Option<Gfx>,
    /// Whether the window is shown (the manager hides while an editor runs).
    visible: bool,
    exit_code: u8,
}

/// How often a launch is polled while the window is hidden or building.
const POLL: Duration = Duration::from_millis(100);

pub fn run(projects_file: std::path::PathBuf, engine_root: std::path::PathBuf) -> u8 {
    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Cannot start the window system: {e}");
            return 1;
        }
    };
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App {
        state: ManagerState::new(projects_file, engine_root),
        window: None,
        gfx: None,
        visible: true,
        exit_code: 0,
    };
    let ran = event_loop.run_app(&mut app);
    // No build or game outlives its manager.
    app.state.shutdown();
    if let Err(e) = ran {
        eprintln!("The window system stopped: {e}");
        return 1;
    }
    app.exit_code
}

impl Gfx {
    fn new(window: &Arc<Window>) -> Result<Self> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance
            .create_surface(window.clone())
            .context("cannot create the window surface")?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .context("no suitable graphics adapter found")?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .context("cannot open the graphics device")?;
        let caps = surface.get_capabilities(&adapter);
        let format = *caps
            .formats
            .first()
            .context("the surface offers no format")?;
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            view_formats: vec![format.add_srgb_suffix()],
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            desired_maximum_frame_latency: 2,
            present_mode: wgpu::PresentMode::Fifo,
        };
        surface.configure(&device, &config);
        let overlay = EditorOverlay::new(window, &device, format);
        Ok(Self {
            instance,
            surface,
            device,
            queue,
            config,
            overlay,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }
}

impl App {
    /// One frame. Returns how long egui can wait before it wants another.
    /// Polls the launch, then hides or shows the window to match the state.
    fn pump(&mut self, event_loop: &ActiveEventLoop) {
        self.state.tick();
        let Some(window) = &self.window else {
            return;
        };
        let want = !self.state.hidden;
        if want != self.visible {
            self.visible = want;
            window.set_visible(want);
            if want {
                window.focus_window();
                window.request_redraw();
            }
        }
        if self.state.launch.is_some() {
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + POLL));
        }
    }

    fn draw(&mut self) -> Option<Duration> {
        if self.state.hidden {
            return None;
        }
        let (window, gfx) = (self.window.as_ref()?, self.gfx.as_mut()?);
        let frame = match gfx.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => t,
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                drop(t);
                gfx.surface.configure(&gfx.device, &gfx.config);
                return Some(Duration::ZERO);
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                gfx.surface.configure(&gfx.device, &gfx.config);
                return Some(Duration::ZERO);
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                match gfx.instance.create_surface(window.clone()) {
                    Ok(s) => {
                        gfx.surface = s;
                        gfx.surface.configure(&gfx.device, &gfx.config);
                    }
                    Err(e) => eprintln!("Cannot recreate the window surface: {e}"),
                }
                return Some(Duration::ZERO);
            }
            // Minimised or hidden: the next window event redraws.
            _ => return None,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gfx.config.format.add_srgb_suffix()),
            ..Default::default()
        });
        let mut encoder = gfx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let state = &mut self.state;
        let repaint_after =
            gfx.overlay
                .run_ui(window, &gfx.device, &gfx.queue, &mut encoder, |ui| {
                    list_view::show(ui, state)
                });
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("manager egui pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            gfx.overlay.render(&mut pass);
        }
        gfx.queue.submit([encoder.finish()]);
        window.pre_present_notify();
        frame.present();
        // A launch is polled while it builds, even if egui has nothing to animate.
        Some(if self.state.launch.is_some() {
            repaint_after.min(POLL)
        } else {
            repaint_after
        })
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("MelonEngine Projects")
            .with_inner_size(LogicalSize::new(
                sizes::MANAGER_WINDOW.x,
                sizes::MANAGER_WINDOW.y,
            ))
            .with_min_inner_size(LogicalSize::new(sizes::MANAGER_MIN.x, sizes::MANAGER_MIN.y));
        #[cfg(target_os = "windows")]
        let attributes = {
            use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
            let scale = event_loop
                .primary_monitor()
                .map_or(1.0, |m| m.scale_factor());
            let icon = |points: u32| {
                let size = LogicalSize::new(points, points).to_physical(scale);
                winit::window::Icon::from_resource(1, Some(size)).expect("embedded engine icon")
            };
            attributes
                .with_window_icon(Some(icon(16)))
                .with_taskbar_icon(Some(icon(32)))
        };
        #[cfg(not(target_os = "windows"))]
        let attributes = {
            let pixels = melon_editor::engine_icon();
            let (width, height) = pixels.dimensions();
            let icon = winit::window::Icon::from_rgba(pixels.into_raw(), width, height)
                .expect("embedded engine icon");
            attributes.with_window_icon(Some(icon))
        };
        let window = match event_loop.create_window(attributes) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("Cannot create the window: {e}");
                self.exit_code = 1;
                event_loop.exit();
                return;
            }
        };
        match Gfx::new(&window) {
            Ok(g) => self.gfx = Some(g),
            Err(e) => {
                eprintln!("Cannot start graphics: {e:#}");
                self.exit_code = 1;
                event_loop.exit();
                return;
            }
        }
        window.request_redraw();
        self.window = Some(window);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.pump(event_loop);
        if matches!(cause, StartCause::ResumeTimeReached { .. })
            && !self.state.hidden
            && let Some(w) = &self.window
        {
            w.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let (Some(window), Some(gfx)) = (self.window.clone(), self.gfx.as_mut()) else {
            return;
        };
        match &event {
            WindowEvent::CloseRequested => {
                self.state.shutdown();
                event_loop.exit();
                return;
            }
            WindowEvent::Resized(size) => gfx.resize(size.width, size.height),
            WindowEvent::Focused(true) => self.state.apply(Action::Refresh),
            WindowEvent::RedrawRequested => {
                match self.draw() {
                    Some(d) if d.is_zero() => window.request_redraw(),
                    Some(d) => match Instant::now().checked_add(d) {
                        Some(t) => event_loop.set_control_flow(ControlFlow::WaitUntil(t)),
                        None => event_loop.set_control_flow(ControlFlow::Wait),
                    },
                    None => {}
                }
                return;
            }
            _ => {}
        }
        gfx.overlay.on_window_event(&window, &event);
        if !self.state.hidden {
            window.request_redraw();
        }
    }
}
