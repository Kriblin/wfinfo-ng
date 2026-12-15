//! Overlays on a Wayland layer surface (`zwlr_layer_shell_v1`).
//!
//! Wayland gives no window a position or a place above the others, so the overlay viewports
//! (see `overlay_viewport` in `main_window`) only work on X11. A layer surface on the overlay
//! layer stays above fullscreen windows, including the game under XWayland. This module covers
//! the game's output with one transparent, click-through layer surface while there is something
//! to show, and none otherwise, so the game can be scanned out directly. The game's output is the
//! Wayland output named like the game's XWayland monitor (see [`crate::capture::monitors`]). It draws the whole
//! [`OverlayScene`] with its own egui context and wgpu renderer, on its own thread with its own
//! Wayland connection, so it does not depend on how the main window is shown.
//!
//! KWin, Hyprland, Sway and other wlroots compositors, niri and COSMIC offer the protocol;
//! GNOME does not. There [`LayerOverlay::spawn`] fails and the viewports are used.

use std::{
    ptr::NonNull,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, anyhow, bail};
use eframe::egui;
use egui_wgpu::wgpu;
use log::{debug, error, info, warn};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region, Surface},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, LoopHandle, LoopSignal, RegistrationToken,
            channel::{self, Channel, Sender},
            timer::{TimeoutAction, Timer},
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

use crate::{
    capture::monitors::XMonitor,
    ui::{
        overlay::{OverlayScene, OverlaySink, OverlayUi, ShownRewards, compose_scene, draw_scene},
        state::ScanStatus,
        theme,
    },
};

/// How long to wait before drawing again after a frame could not be drawn.
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// How long to wait before making a new surface after the compositor closed one.
const REOPEN_DELAY: Duration = Duration::from_secs(1);

/// Repaint requests further away than this are ignored; egui uses `Duration::MAX` for "never".
const MAX_REPAINT_DELAY: Duration = Duration::from_secs(60);

/// How many surfaces may be lost in a row before the overlay gives up, as the GPU is gone.
const MAX_LOST_SURFACES: u32 = 5;

/// What the overlay thread is told.
enum Message {
    Ui(OverlayUi),
    Rewards(ShownRewards),
    /// The scan status changed; it is read from the shared [`ScanStatus`].
    Status,
}

/// Handle to the overlay thread. Dropping it closes the layer surface.
pub struct LayerOverlay {
    sender: Sender<Message>,
    /// Cleared when the thread ends, also by a panic.
    alive: Arc<AtomicBool>,
    /// What was sent last, so unchanged parts are not drawn again.
    last_ui: Mutex<Option<OverlayUi>>,
    last_rewards: Mutex<Option<ShownRewards>>,
}

/// Clears the alive flag when the overlay thread ends, however it ends.
struct AliveGuard(Arc<AtomicBool>);

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
        if thread::panicking() {
            error!("The layer-shell overlay crashed; overlays are not shown until a restart");
        }
    }
}

impl LayerOverlay {
    /// Starts the thread that draws the overlays on layer surfaces.
    ///
    /// # Errors
    /// Fails if there is no Wayland compositor, if it does not offer `zwlr_layer_shell_v1`, or
    /// if wgpu cannot draw transparent surfaces on it.
    pub fn spawn(status: &ScanStatus) -> anyhow::Result<Self> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            bail!("WAYLAND_DISPLAY is not set");
        }
        let (sender, receiver) = channel::channel::<Message>();
        let (ready_sender, ready_receiver) = mpsc::channel::<anyhow::Result<()>>();
        let alive = Arc::new(AtomicBool::new(true));
        let guard = AliveGuard(Arc::clone(&alive));
        let thread_status = status.clone();
        thread::Builder::new()
            .name("wfinfo-layer-overlay".to_string())
            .spawn(move || {
                let _guard = guard;
                let mut overlay = match OverlayThread::new(receiver, thread_status) {
                    Ok(overlay) => {
                        let _ = ready_sender.send(Ok(()));
                        overlay
                    }
                    Err(error) => {
                        let _ = ready_sender.send(Err(error));
                        return;
                    }
                };
                match overlay.run() {
                    Ok(()) => debug!("Layer-shell overlay ended"),
                    Err(error) => {
                        error!("The layer-shell overlay stopped: {error:#}");
                    }
                }
            })
            .context("cannot start the overlay thread")?;
        ready_receiver
            .recv()
            .map_err(|_| anyhow!("the overlay thread ended during setup"))??;
        // The thread reads the status itself, so it follows it while the main window is hidden.
        let status_sender = sender.clone();
        status.on_change(move || {
            let _ = status_sender.send(Message::Status);
        });
        Ok(Self {
            sender,
            alive,
            last_ui: Mutex::new(None),
            last_rewards: Mutex::new(None),
        })
    }

    /// Sends `message` unless the thread has ended, which it reports itself.
    fn send(&self, message: Message) {
        if self.is_alive() {
            let _ = self.sender.send(message);
        }
    }
}

/// Stores `value` in `last` and returns whether it differs from the value stored before.
fn changed<T: PartialEq + Clone>(last: &Mutex<Option<T>>, value: &T) -> bool {
    let Ok(mut last) = last.lock() else {
        return true;
    };
    if last.as_ref() == Some(value) {
        return false;
    }
    *last = Some(value.clone());
    true
}

impl OverlaySink for LayerOverlay {
    fn set_ui(&self, ui: OverlayUi) {
        if changed(&self.last_ui, &ui) {
            self.send(Message::Ui(ui));
        }
    }

    fn show_rewards(&self, rewards: ShownRewards) {
        if changed(&self.last_rewards, &rewards) {
            self.send(Message::Rewards(rewards));
        }
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
}

/// The overlay thread: its event loop and the state its Wayland handlers change.
struct OverlayThread {
    event_loop: EventLoop<'static, OverlayState>,
    state: OverlayState,
}

impl OverlayThread {
    fn new(receiver: Channel<Message>, status: ScanStatus) -> anyhow::Result<Self> {
        // Declared first, so on every error path it is dropped after the wgpu objects below.
        let connection =
            Connection::connect_to_env().context("cannot connect to the Wayland compositor")?;
        let (globals, event_queue) =
            registry_queue_init::<OverlayState>(&connection).context("Wayland registry")?;
        let qh = event_queue.handle();

        let compositor =
            CompositorState::bind(&globals, &qh).context("wl_compositor is not available")?;
        let layer_shell = LayerShell::bind(&globals, &qh)
            .context("the compositor does not offer zwlr_layer_shell_v1")?;

        let event_loop: EventLoop<'static, OverlayState> =
            EventLoop::try_new().context("cannot create the overlay event loop")?;
        let handle = event_loop.handle();
        WaylandSource::new(connection.clone(), event_queue)
            .insert(handle.clone())
            .map_err(|error| anyhow!("cannot watch the Wayland connection: {error}"))?;
        handle
            .insert_source(receiver, |event, (), state| match event {
                // Every queued message is taken before the timer fires, so a burst of them is
                // drawn once.
                channel::Event::Msg(message) => {
                    state.receive(message);
                    state.schedule_draw(Duration::ZERO);
                }
                channel::Event::Closed => state.signal.stop(),
            })
            .map_err(|error| anyhow!("cannot watch the scene channel: {error}"))?;

        // A plain surface, never shown, to choose a GPU that can draw on this compositor.
        let probe = Surface::new(&compositor, &qh).context("cannot create a wl_surface")?;
        let gpu = Gpu::new(&connection, probe.wl_surface())?;
        drop(probe);

        let egui = egui::Context::default();
        theme::install(&egui);

        let state = OverlayState {
            surface: None,
            gpu,
            registry: RegistryState::new(&globals),
            output: OutputState::new(&globals, &qh),
            layer_shell,
            compositor,
            qh,
            egui,
            started: Instant::now(),
            ui: OverlayUi::default(),
            rewards: None,
            status,
            scene: OverlayScene::default(),
            lost_surfaces: 0,
            redraw: None,
            loop_handle: handle,
            signal: event_loop.get_signal(),
            connection,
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
    /// The layer surface, while the scene shows something. Declared first, so the wgpu surface
    /// in it is dropped before the GPU and the Wayland connection it was made from.
    surface: Option<OverlaySurface>,
    gpu: Gpu,
    registry: RegistryState,
    output: OutputState,
    layer_shell: LayerShell,
    compositor: CompositorState,
    qh: QueueHandle<OverlayState>,
    egui: egui::Context,
    started: Instant,
    ui: OverlayUi,
    rewards: Option<ShownRewards>,
    status: ScanStatus,
    /// The scene drawn last.
    scene: OverlayScene,
    /// Surfaces lost in a row; see [`MAX_LOST_SURFACES`].
    lost_surfaces: u32,
    /// The timer of the next draw and when it fires.
    redraw: Option<(Instant, RegistrationToken)>,
    loop_handle: LoopHandle<'static, OverlayState>,
    signal: LoopSignal,
    connection: Connection,
}

/// One mapped layer surface and its swapchain.
struct OverlaySurface {
    /// Declared before `layer`, so it is dropped before the Wayland surface it draws on.
    target: wgpu::Surface<'static>,
    layer: LayerSurface,
    config: Option<wgpu::SurfaceConfiguration>,
    /// Size in points, once the compositor has configured the surface.
    size: Option<(u32, u32)>,
    /// Integer scale of the output the surface is on.
    output_scale: u32,
    /// The scale drawn at: the output scale, lower if the buffer would be too large.
    buffer_scale: u32,
    /// The game's monitor, if the surface is on its output; `None` if the compositor chose the
    /// output.
    monitor: Option<XMonitor>,
}

/// What happened to one frame.
enum FrameOutcome {
    /// Drawn; egui wants the next frame after this long.
    Drawn(Duration),
    /// No frame could be drawn now; try again soon.
    Skipped,
    /// The surface is unusable; make a new one.
    Lost,
}

impl OverlayState {
    /// Draws after `delay`, unless a draw is already due by then.
    fn schedule_draw(&mut self, delay: Duration) {
        let deadline = Instant::now() + delay;
        if let Some((due, token)) = self.redraw {
            if due <= deadline {
                return;
            }
            self.loop_handle.remove(token);
        }
        match self
            .loop_handle
            .insert_source(Timer::from_deadline(deadline), |_, (), state| {
                state.redraw = None;
                state.draw();
                TimeoutAction::Drop
            }) {
            Ok(token) => self.redraw = Some((deadline, token)),
            Err(error) => {
                self.redraw = None;
                warn!("Cannot schedule an overlay frame: {error}");
            }
        }
    }

    /// Brings the surface in line with the scene: none while it is empty, so nothing covers the
    /// game, and drawn otherwise.
    fn draw(&mut self) {
        let now = Instant::now();
        let (scene, next_change) =
            compose_scene(&self.ui, self.rewards.as_ref(), self.status.view(now), now);
        self.scene = scene;
        if let Some(next) = next_change {
            self.schedule_draw(next);
        }
        if self.scene.is_empty() {
            if self.surface.take().is_some() {
                debug!("Overlay surface closed: nothing to show");
            }
            return;
        }
        // On the game's output if the compositor has it, wherever the compositor likes otherwise.
        let output = self.scene.monitor.as_ref().and_then(|monitor| {
            self.output_named(&monitor.name)
                .map(|output| (output, monitor))
        });
        let placed = output.as_ref().map(|(_, monitor)| (*monitor).clone());
        if self
            .surface
            .as_ref()
            .is_some_and(|surface| surface.monitor != placed)
        {
            debug!("Overlay surface moves to {placed:?}");
            self.surface = None;
        }
        let Some(surface) = &mut self.surface else {
            let output = output.map(|(output, _)| output);
            if let Err(error) = self.open_surface(output.as_ref(), placed) {
                warn!("Cannot open the overlay surface: {error:#}");
                self.schedule_draw(REOPEN_DELAY);
            }
            // Drawn once the compositor configures it.
            return;
        };
        let outcome = draw_frame(
            surface,
            &mut self.gpu,
            &self.egui,
            &self.scene,
            self.started.elapsed(),
        );
        if !matches!(outcome, FrameOutcome::Lost) {
            self.lost_surfaces = 0;
        }
        match outcome {
            FrameOutcome::Drawn(next) if next <= MAX_REPAINT_DELAY => self.schedule_draw(next),
            FrameOutcome::Drawn(_) => {}
            FrameOutcome::Skipped => self.schedule_draw(RETRY_DELAY),
            FrameOutcome::Lost => {
                self.surface = None;
                self.lost_surfaces += 1;
                if self.lost_surfaces >= MAX_LOST_SURFACES {
                    error!(
                        "The overlay lost {MAX_LOST_SURFACES} surfaces in a row; stopping it, as \
                         the GPU no longer draws on them"
                    );
                    self.signal.stop();
                } else {
                    self.schedule_draw(RETRY_DELAY);
                }
            }
        }
    }

    /// Takes in what the overlay thread was told.
    fn receive(&mut self, message: Message) {
        match message {
            Message::Ui(ui) => self.ui = ui,
            Message::Rewards(rewards) => {
                // The scan thread and the main window both send rewards; never go back to an
                // older scan.
                if self
                    .rewards
                    .as_ref()
                    .is_none_or(|shown| rewards.at >= shown.at)
                {
                    self.rewards = Some(rewards);
                }
            }
            Message::Status => {}
        }
    }

    /// The Wayland output called `name`, if there is one.
    fn output_named(&self, name: &str) -> Option<wl_output::WlOutput> {
        self.output.outputs().find(|output| {
            self.output
                .info(output)
                .and_then(|info| info.name)
                .is_some_and(|output_name| output_name == name)
        })
    }

    /// Creates the layer surface on `output` (the game's `monitor`), or on an output the
    /// compositor chooses. It is shown once it is configured and drawn on.
    fn open_surface(
        &mut self,
        output: Option<&wl_output::WlOutput>,
        monitor: Option<XMonitor>,
    ) -> anyhow::Result<()> {
        let surface = Surface::new(&self.compositor, &self.qh).context("wl_surface")?;
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            surface,
            Layer::Overlay,
            Some("wfinfo-rs"),
            output,
        );
        // The whole output: anchored to every edge with no size of its own.
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // An empty input region lets every click through to the game. The compositor copies it
        // on commit, so it can be destroyed afterwards.
        let input_region = Region::new(&self.compositor).context("wl_region")?;
        layer.set_input_region(Some(input_region.wl_region()));
        let target =
            create_wayland_surface(&self.gpu.instance, &self.connection, layer.wl_surface())?;
        layer.commit();
        drop(input_region);
        self.surface = Some(OverlaySurface {
            target,
            layer,
            config: None,
            size: None,
            output_scale: 1,
            buffer_scale: 1,
            monitor,
        });
        Ok(())
    }

    /// Resizes the swapchain to the surface size and scale, then draws.
    fn reconfigure(&mut self) {
        let Some(surface) = &mut self.surface else {
            return;
        };
        let Some((width, height)) = surface.size else {
            return;
        };
        let max = self
            .gpu
            .render_state
            .device
            .limits()
            .max_texture_dimension_2d;
        surface.buffer_scale = buffer_scale(width, height, surface.output_scale, max);
        let physical = physical_size(width, height, surface.buffer_scale, max);
        surface
            .layer
            .wl_surface()
            .set_buffer_scale(i32::try_from(surface.buffer_scale).unwrap_or(1));
        surface.config = self.gpu.configure(&surface.target, physical);
        self.schedule_draw(Duration::ZERO);
    }

    /// Places the surface again, as the game's output may have come or gone.
    fn outputs_changed(&mut self) {
        if !self.scene.is_empty() {
            self.schedule_draw(Duration::ZERO);
        }
    }

    /// Whether `layer` is the surface shown now, as events for closed surfaces can still come.
    fn is_current(&self, layer: &LayerSurface) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|surface| &surface.layer == layer)
    }
}

/// The highest scale, up to `output_scale`, at which a `width` × `height` point surface fits in
/// textures of `max` pixels.
fn buffer_scale(width: u32, height: u32, output_scale: u32, max: u32) -> u32 {
    let largest = width.max(height).max(1);
    output_scale.min(max / largest).max(1)
}

/// The swapchain size in pixels, cut to `max` if even scale 1 is too large.
fn physical_size(width: u32, height: u32, scale: u32, max: u32) -> (u32, u32) {
    (
        width.saturating_mul(scale).min(max),
        height.saturating_mul(scale).min(max),
    )
}

/// Draws one frame of `scene` on `surface`.
fn draw_frame(
    surface: &OverlaySurface,
    gpu: &mut Gpu,
    egui: &egui::Context,
    scene: &OverlayScene,
    time: Duration,
) -> FrameOutcome {
    let (Some(config), Some(_)) = (&surface.config, surface.size) else {
        return FrameOutcome::Skipped;
    };
    let pixels_per_point = surface.buffer_scale as f32;
    let screen = egui::vec2(
        config.width as f32 / pixels_per_point,
        config.height as f32 / pixels_per_point,
    );
    let mut input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        time: Some(time.as_secs_f64()),
        max_texture_side: Some(gpu.render_state.device.limits().max_texture_dimension_2d as usize),
        ..Default::default()
    };
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .native_pixels_per_point = Some(pixels_per_point);

    let output = egui.run_ui(input, |ui| {
        draw_scene(ui, scene, screen, surface.monitor.as_ref());
    });
    let next = output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
    let primitives = egui.tessellate(output.shapes, output.pixels_per_point);
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: [config.width, config.height],
        pixels_per_point: output.pixels_per_point,
    };
    match gpu.paint(
        &surface.target,
        config,
        &primitives,
        output.textures_delta,
        &screen,
    ) {
        PaintOutcome::Presented => FrameOutcome::Drawn(next),
        PaintOutcome::Skipped => FrameOutcome::Skipped,
        PaintOutcome::Lost => FrameOutcome::Lost,
    }
}

/// What happened when painting on the swapchain.
enum PaintOutcome {
    Presented,
    Skipped,
    Lost,
}

/// The wgpu device and the egui renderer that draw the overlay.
struct Gpu {
    instance: wgpu::Instance,
    render_state: egui_wgpu::RenderState,
    /// A transparent alpha mode the surfaces support.
    alpha_mode: wgpu::CompositeAlphaMode,
}

impl Gpu {
    /// Chooses a GPU that can draw on `probe`, a surface of `connection`.
    fn new(connection: &Connection, probe: &wl_surface::WlSurface) -> anyhow::Result<Self> {
        let setup = egui_wgpu::WgpuConfiguration::default();
        let instance = pollster::block_on(setup.wgpu_setup.new_instance());
        let target = create_wayland_surface(&instance, connection, probe)?;
        let render_state = pollster::block_on(egui_wgpu::RenderState::create(
            &setup,
            &instance,
            Some(&target),
            egui_wgpu::RendererOptions::default(),
        ))
        .context("no GPU adapter can draw on the overlay surface")?;
        let capabilities = target.get_capabilities(&render_state.adapter);
        // egui draws premultiplied colours. Without a transparent mode the overlay would be an
        // opaque layer over the whole game.
        let alpha_mode = [
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::PostMultiplied,
        ]
        .into_iter()
        .find(|mode| capabilities.alpha_modes.contains(mode))
        .with_context(|| {
            format!(
                "the overlay surface cannot be transparent (alpha modes {:?})",
                capabilities.alpha_modes
            )
        })?;
        Ok(Self {
            instance,
            render_state,
            alpha_mode,
        })
    }

    /// Configures `target` for `(width, height)` pixels. `None` if the adapter cannot draw on it.
    fn configure(
        &self,
        target: &wgpu::Surface<'static>,
        (width, height): (u32, u32),
    ) -> Option<wgpu::SurfaceConfiguration> {
        if width == 0 || height == 0 {
            return None;
        }
        let Some(default) = target.get_default_config(&self.render_state.adapter, width, height)
        else {
            warn!("The GPU adapter cannot draw on the overlay surface");
            return None;
        };
        let format = self.render_state.target_format;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: self.alpha_mode,
            view_formats: vec![format],
            ..default
        };
        target.configure(&self.render_state.device, &config);
        Some(config)
    }

    /// Uploads the texture changes, then draws `primitives` if `target` has a frame.
    ///
    /// The texture changes are applied even when no frame is drawn, as egui sends each only once.
    fn paint(
        &mut self,
        target: &wgpu::Surface<'static>,
        config: &wgpu::SurfaceConfiguration,
        primitives: &[egui::ClippedPrimitive],
        mut textures: egui::TexturesDelta,
        screen: &egui_wgpu::ScreenDescriptor,
    ) -> PaintOutcome {
        let device = &self.render_state.device;
        let queue = &self.render_state.queue;
        let mut renderer = self.render_state.renderer.write();
        for (id, deltas) in &textures.set {
            for delta in deltas {
                renderer.update_texture(device, queue, *id, delta);
            }
        }

        let outcome = match target.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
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
                PaintOutcome::Presented
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                target.configure(device, config);
                PaintOutcome::Skipped
            }
            wgpu::CurrentSurfaceTexture::Lost => PaintOutcome::Lost,
            other => {
                debug!("Overlay frame skipped: {other:?}");
                PaintOutcome::Skipped
            }
        };

        // Freed only after the submit, which may still use them.
        for id in &textures.free {
            renderer.free_texture(id);
        }
        textures.clear();
        outcome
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
    // SAFETY: the display and the surface are live Wayland objects, and every caller drops the
    // returned surface before both: `OverlaySurface` declares it before its layer surface, and
    // `OverlayState` declares `surface` before `connection`. During setup the probe surface and
    // the connection are locals declared before the wgpu surface, so they are dropped after it.
    unsafe { instance.create_surface_unsafe(target) }.context("cannot create a wgpu surface")
}

impl CompositorHandler for OverlayState {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        let Some(current) = &mut self.surface else {
            return;
        };
        let Ok(new_factor) = u32::try_from(new_factor) else {
            return;
        };
        if current.layer.wl_surface() == surface
            && new_factor > 0
            && new_factor != current.output_scale
        {
            current.output_scale = new_factor;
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
        self.outputs_changed();
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.outputs_changed();
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.outputs_changed();
    }
}

impl LayerShellHandler for OverlayState {
    /// The output went away, for example. A new surface is opened on the game's output, or
    /// another one.
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        if !self.is_current(layer) {
            return;
        }
        warn!("The compositor closed the overlay surface; opening a new one");
        self.surface = None;
        self.schedule_draw(REOPEN_DELAY);
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if !self.is_current(layer) {
            return;
        }
        let (width, height) = configure.new_size;
        if width == 0 || height == 0 {
            warn!("The compositor gave the overlay surface no size");
            return;
        }
        debug!("Overlay surface configured: {width}x{height} points");
        if let Some(surface) = &mut self.surface {
            surface.size = Some((width, height));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_scale_keeps_the_swapchain_within_texture_limits() {
        assert_eq!(buffer_scale(1920, 1080, 2, 8192), 2);
        assert_eq!(buffer_scale(1920, 1080, 1, 8192), 1);
        // 6144 points wide at scale 2 would be 12288 pixels.
        assert_eq!(buffer_scale(6144, 1728, 2, 8192), 1);
        assert_eq!(buffer_scale(10000, 1000, 2, 8192), 1);
    }

    #[test]
    fn physical_size_is_cut_to_the_texture_limit() {
        assert_eq!(physical_size(1920, 1080, 2, 8192), (3840, 2160));
        assert_eq!(physical_size(10000, 1000, 1, 8192), (8192, 1000));
    }
}
