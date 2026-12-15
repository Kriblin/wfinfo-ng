//! Overlays on a Wayland layer surface (`zwlr_layer_shell_v1`).
//!
//! Wayland gives no window a position or a place above the others, so the overlay viewports
//! (see `overlay_viewport` in `main_window`) only work on X11. A layer surface on the overlay
//! layer stays above fullscreen windows, including the game under XWayland. This module covers
//! one output with one transparent, click-through layer surface. It draws the whole
//! [`OverlayScene`] on it with its own egui context and wgpu renderer, on its own thread with
//! its own Wayland connection. The main and tool windows are unaffected, so they can stay on
//! X11 together with the global hotkeys.
//!
//! KWin, Hyprland, Sway and other wlroots compositors, niri and COSMIC offer the protocol;
//! GNOME does not. There [`LayerOverlay::spawn`] fails and the viewports are used.

use std::{
    ptr::NonNull,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, anyhow, bail};
use eframe::egui;
use egui_wgpu::wgpu;
use log::{debug, info, warn};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, LoopSignal,
            channel::{self, Channel, Sender},
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_surface},
};

use crate::ui::{
    overlay::{OverlayScene, OverlaySink, draw_scene},
    theme,
};

/// The most frames drawn for one change, for egui passes that ask for another frame at once
/// (such as an area that measures its size first).
const MAX_FOLLOW_UP_FRAMES: usize = 3;

/// Handle to the overlay thread. Dropping it closes the layer surface.
pub struct LayerOverlay {
    sender: Sender<OverlayScene>,
    /// The scene sent last, so an unchanged scene is not drawn again.
    last: Mutex<Option<OverlayScene>>,
}

impl LayerOverlay {
    /// Opens a layer surface for the overlays and starts the thread that draws on it.
    ///
    /// # Errors
    /// Fails if there is no Wayland compositor, if it does not offer `zwlr_layer_shell_v1`, or
    /// if wgpu cannot draw on the surface.
    pub fn spawn() -> anyhow::Result<Self> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            bail!("WAYLAND_DISPLAY is not set");
        }
        let (sender, receiver) = channel::channel::<OverlayScene>();
        let (ready_sender, ready_receiver) = mpsc::channel::<anyhow::Result<()>>();
        thread::Builder::new()
            .name("wfinfo-layer-overlay".to_string())
            .spawn(move || {
                let mut overlay = match OverlayThread::new(receiver) {
                    Ok(overlay) => {
                        let _ = ready_sender.send(Ok(()));
                        overlay
                    }
                    Err(error) => {
                        let _ = ready_sender.send(Err(error));
                        return;
                    }
                };
                if let Err(error) = overlay.run() {
                    warn!("Layer-shell overlay stopped: {error:#}");
                }
            })
            .context("cannot start the overlay thread")?;
        ready_receiver
            .recv()
            .map_err(|_| anyhow!("the overlay thread ended during setup"))??;
        Ok(Self {
            sender,
            last: Mutex::new(None),
        })
    }
}

impl OverlaySink for LayerOverlay {
    fn show(&self, scene: OverlayScene) {
        let Ok(mut last) = self.last.lock() else {
            return;
        };
        if last.as_ref() == Some(&scene) {
            return;
        }
        *last = Some(scene.clone());
        if self.sender.send(scene).is_err() {
            debug!("Layer-shell overlay thread is gone; scene dropped");
        }
    }
}

/// The overlay thread: its event loop and the state its Wayland handlers change.
struct OverlayThread {
    event_loop: EventLoop<'static, OverlayState>,
    state: OverlayState,
}

impl OverlayThread {
    fn new(receiver: Channel<OverlayScene>) -> anyhow::Result<Self> {
        let connection =
            Connection::connect_to_env().context("cannot connect to the Wayland compositor")?;
        let (globals, event_queue) =
            registry_queue_init::<OverlayState>(&connection).context("Wayland registry")?;
        let qh = event_queue.handle();

        let compositor =
            CompositorState::bind(&globals, &qh).context("wl_compositor is not available")?;
        let layer_shell = LayerShell::bind(&globals, &qh)
            .context("the compositor does not offer zwlr_layer_shell_v1")?;

        let surface = compositor.create_surface(&qh);
        let layer =
            layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("wfinfo-rs"), None);
        // The whole output: anchored to every edge with no size of its own.
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // An empty input region lets every click through to the game.
        let input_region = Region::new(&compositor).context("cannot create a wl_region")?;
        layer.set_input_region(Some(input_region.wl_region()));
        layer.commit();

        let gpu = Gpu::new(&connection, layer.wl_surface())?;
        let kept_connection = connection.clone();

        let event_loop: EventLoop<'static, OverlayState> =
            EventLoop::try_new().context("cannot create the overlay event loop")?;
        let handle = event_loop.handle();
        WaylandSource::new(connection, event_queue)
            .insert(handle.clone())
            .map_err(|error| anyhow!("cannot watch the Wayland connection: {error}"))?;
        handle
            .insert_source(receiver, |event, (), state| match event {
                channel::Event::Msg(scene) => {
                    state.scene = scene;
                    state.draw();
                }
                channel::Event::Closed => state.signal.stop(),
            })
            .map_err(|error| anyhow!("cannot watch the scene channel: {error}"))?;

        let egui = egui::Context::default();
        theme::install(&egui);

        let state = OverlayState {
            registry: RegistryState::new(&globals),
            output: OutputState::new(&globals, &qh),
            gpu,
            layer,
            _connection: kept_connection,
            _input_region: input_region,
            _compositor: compositor,
            egui,
            started: Instant::now(),
            size: None,
            scale: 1,
            scene: OverlayScene::default(),
            signal: event_loop.get_signal(),
        };
        Ok(Self { event_loop, state })
    }

    fn run(&mut self) -> anyhow::Result<()> {
        info!("Overlays: Wayland layer shell");
        self.event_loop
            .run(None, &mut self.state, |_| {})
            .context("overlay event loop")
    }
}

/// What the Wayland handlers of the overlay thread work on.
struct OverlayState {
    registry: RegistryState,
    output: OutputState,
    /// Declared before `layer` and `_connection`, so the wgpu surface is dropped before the
    /// Wayland surface and the connection it was made from.
    gpu: Gpu,
    layer: LayerSurface,
    _connection: Connection,
    _input_region: Region,
    _compositor: CompositorState,
    egui: egui::Context,
    started: Instant,
    /// Size of the surface in points, once the compositor has configured it.
    size: Option<(u32, u32)>,
    /// Integer buffer scale of the output the surface is on.
    scale: i32,
    scene: OverlayScene,
    signal: LoopSignal,
}

impl OverlayState {
    /// Draws the current scene, if the surface has been configured.
    fn draw(&mut self) {
        let Some((width, height)) = self.size else {
            return;
        };
        for _ in 0..MAX_FOLLOW_UP_FRAMES {
            let again = self.draw_frame(width, height);
            if !again {
                break;
            }
        }
    }

    /// Draws one frame. Returns whether egui asked for another frame at once.
    fn draw_frame(&mut self, width: u32, height: u32) -> bool {
        let pixels_per_point = self.scale as f32;
        let screen = egui::vec2(width as f32, height as f32);
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            time: Some(self.started.elapsed().as_secs_f64()),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(pixels_per_point);

        let scene = &self.scene;
        let output = self.egui.run_ui(input, |ui| draw_scene(ui, scene, screen));
        let again = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|viewport| viewport.repaint_delay == Duration::ZERO);
        let primitives = self.egui.tessellate(output.shapes, output.pixels_per_point);
        let physical = [
            width * self.scale.unsigned_abs(),
            height * self.scale.unsigned_abs(),
        ];
        self.gpu.paint(
            &primitives,
            output.textures_delta,
            &egui_wgpu::ScreenDescriptor {
                size_in_pixels: physical,
                pixels_per_point: output.pixels_per_point,
            },
        );
        again
    }

    /// Resizes the swapchain to the surface size and scale, then draws.
    fn reconfigure(&mut self) {
        let Some((width, height)) = self.size else {
            return;
        };
        self.layer.wl_surface().set_buffer_scale(self.scale);
        self.gpu.configure(
            width * self.scale.unsigned_abs(),
            height * self.scale.unsigned_abs(),
        );
        self.draw();
    }
}

/// The wgpu device, the surface and the egui renderer that draw the overlay.
struct Gpu {
    surface: wgpu::Surface<'static>,
    render_state: egui_wgpu::RenderState,
    config: Option<wgpu::SurfaceConfiguration>,
}

impl Gpu {
    fn new(connection: &Connection, surface: &wl_surface::WlSurface) -> anyhow::Result<Self> {
        let setup = egui_wgpu::WgpuConfiguration::default();
        let instance = pollster::block_on(setup.wgpu_setup.new_instance());
        let surface = create_wayland_surface(&instance, connection, surface)?;
        let render_state = pollster::block_on(egui_wgpu::RenderState::create(
            &setup,
            &instance,
            Some(&surface),
            egui_wgpu::RendererOptions::default(),
        ))
        .context("no GPU adapter can draw on the overlay surface")?;
        Ok(Self {
            surface,
            render_state,
            config: None,
        })
    }

    fn configure(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let capabilities = self.surface.get_capabilities(&self.render_state.adapter);
        // egui draws premultiplied colours.
        let alpha_mode = [
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::PostMultiplied,
        ]
        .into_iter()
        .find(|mode| capabilities.alpha_modes.contains(mode))
        .unwrap_or(wgpu::CompositeAlphaMode::Auto);
        if alpha_mode == wgpu::CompositeAlphaMode::Auto {
            warn!("The overlay surface has no transparent alpha mode; it may cover the game");
        }
        let format = self.render_state.target_format;
        let Some(default) =
            self.surface
                .get_default_config(&self.render_state.adapter, width, height)
        else {
            warn!("The GPU adapter cannot draw on the overlay surface");
            return;
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![format],
            ..default
        };
        self.surface.configure(&self.render_state.device, &config);
        self.config = Some(config);
    }

    /// Uploads the texture changes, then draws `primitives` if the surface has a frame.
    ///
    /// The texture changes are applied even when no frame is drawn, as egui sends each only once.
    fn paint(
        &mut self,
        primitives: &[egui::ClippedPrimitive],
        mut textures: egui::TexturesDelta,
        screen: &egui_wgpu::ScreenDescriptor,
    ) {
        let device = &self.render_state.device;
        let queue = &self.render_state.queue;
        let mut renderer = self.render_state.renderer.write();
        for (id, deltas) in &textures.set {
            for delta in deltas {
                renderer.update_texture(device, queue, *id, delta);
            }
        }

        if let Some(frame) =
            self.config
                .as_ref()
                .and_then(|config| match self.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(frame)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Some(frame),
                    wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                        self.surface.configure(device, config);
                        None
                    }
                    other => {
                        debug!("Overlay frame skipped: {other:?}");
                        None
                    }
                })
        {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("wfinfo overlay"),
            });
            let user_buffers =
                renderer.update_buffers(device, queue, &mut encoder, primitives, screen);
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            {
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("wfinfo overlay"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                renderer.render(&mut pass.forget_lifetime(), primitives, screen);
            }
            queue.submit(user_buffers.into_iter().chain([encoder.finish()]));
            queue.present(frame);
        }

        // Freed only after the submit, which may still use them.
        for id in &textures.free {
            renderer.free_texture(id);
        }
        textures.clear();
    }
}

/// Makes a wgpu surface for a Wayland surface of `connection`.
#[expect(
    unsafe_code,
    reason = "wgpu takes raw Wayland handles only through an unsafe call; the handles stay valid \
              because the connection and the surface outlive the wgpu surface (see `OverlayState`)"
)]
fn create_wayland_surface(
    instance: &wgpu::Instance,
    connection: &Connection,
    surface: &wl_surface::WlSurface,
) -> anyhow::Result<wgpu::Surface<'static>> {
    let display = NonNull::new(connection.backend().display_ptr().cast())
        .context("the Wayland connection has no display pointer")?;
    let window =
        NonNull::new(surface.id().as_ptr().cast()).context("the Wayland surface has no pointer")?;
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
            display,
        ))),
        raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(window)),
    };
    // SAFETY: the display and the surface are live Wayland objects. `OverlayState` keeps the
    // connection and the surface in fields declared after `gpu`, which owns the returned
    // surface, so both outlive it.
    unsafe { instance.create_surface_unsafe(target) }.context("cannot create a wgpu surface")
}

impl CompositorHandler for OverlayState {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if new_factor != self.scale && new_factor > 0 {
            self.scale = new_factor;
            self.reconfigure();
        }
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for OverlayState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for OverlayState {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _layer: &LayerSurface) {
        warn!("The compositor closed the overlay surface");
        self.signal.stop();
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let (width, height) = configure.new_size;
        if width == 0 || height == 0 {
            warn!("The compositor gave the overlay surface no size");
            return;
        }
        debug!("Overlay surface configured: {width}x{height} points");
        self.size = Some((width, height));
        self.reconfigure();
    }
}

impl ProvidesRegistryState for OverlayState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_compositor!(OverlayState);
delegate_output!(OverlayState);
delegate_layer!(OverlayState);
delegate_registry!(OverlayState);
