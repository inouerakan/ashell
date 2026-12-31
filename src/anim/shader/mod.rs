pub mod builtins;
pub mod gl_runner;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::gdk;
use gtk4::graphene;
use gtk4::prelude::*;

pub use builtins::{resolve_shader_source, watch_shader_dirs};
pub use gl_runner::{GlRunner, ShaderUniforms};

pub const MAX_CONCURRENT_GL_AREAS: usize = 2;
pub const MIN_SHADER_DURATION_MS: u32 = 50;
pub const MAX_SHADER_DURATION_MS: u32 = 1000;
pub const SLOW_FRAME_THRESHOLD_SECS: f64 = 0.028;
pub const SLOW_FRAME_FALLBACK_STREAK: u8 = 3;

thread_local! {
    static ACTIVE_GL_AREAS: Cell<usize> = const { Cell::new(0) };
    static SHADER_FALLBACK_COUNT: Cell<u64> = const { Cell::new(0) };
    static LAST_SHADER_FALLBACK_REASON: RefCell<String> = const { RefCell::new(String::new()) };
    static POWER_SAVER_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static POWER_SAVER_LITE_ANIM: Cell<bool> = const { Cell::new(true) };
    static ACTIVE_ANIM_TICKS: Cell<usize> = const { Cell::new(0) };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimPerfSnapshot {
    pub active_ticks: usize,
    pub active_gl_areas: usize,
    pub shader_fallbacks: u64,
    pub last_fallback_reason: String,
    pub power_saver_downgrade: bool,
}

pub fn set_power_saver_active(active: bool) {
    POWER_SAVER_ACTIVE.with(|c| c.set(active));
}

pub fn set_power_saver_lite_anim(enabled: bool) {
    POWER_SAVER_LITE_ANIM.with(|c| c.set(enabled));
}

pub fn should_downgrade_shader_for_power_saver() -> bool {
    POWER_SAVER_LITE_ANIM.with(Cell::get) && POWER_SAVER_ACTIVE.with(Cell::get)
}

pub fn record_tick_started() {
    ACTIVE_ANIM_TICKS.with(|c| c.set(c.get().saturating_add(1)));
}

pub fn record_tick_stopped() {
    ACTIVE_ANIM_TICKS.with(|c| c.set(c.get().saturating_sub(1)));
}

pub fn record_shader_fallback_reason(reason: impl Into<String>) {
    let reason = reason.into();
    SHADER_FALLBACK_COUNT.with(|c| c.set(c.get().saturating_add(1)));
    LAST_SHADER_FALLBACK_REASON.with(|slot| {
        *slot.borrow_mut() = reason;
    });
}

pub fn can_acquire_gl_area() -> bool {
    ACTIVE_GL_AREAS.with(|c| c.get() < MAX_CONCURRENT_GL_AREAS)
}

pub fn anim_perf_snapshot() -> AnimPerfSnapshot {
    AnimPerfSnapshot {
        active_ticks: ACTIVE_ANIM_TICKS.with(Cell::get),
        active_gl_areas: ACTIVE_GL_AREAS.with(Cell::get),
        shader_fallbacks: SHADER_FALLBACK_COUNT.with(Cell::get),
        last_fallback_reason: LAST_SHADER_FALLBACK_REASON.with(|s| s.borrow().clone()),
        power_saver_downgrade: should_downgrade_shader_for_power_saver(),
    }
}

/// Captured premultiplied RGBA8 snapshot of a GTK4 child widget.
pub struct CapturedTexture {
    pub tex_width: i32,
    pub tex_height: i32,
    pub logical_size: (f32, f32),
    pub rgba: Vec<u8>,
}

/// Failure mode when capturing a child widget's offscreen RGBA8 snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    /// Widget layout/renderer/render-node is not ready yet; retry on the next frame tick.
    NotReady(&'static str),
    /// Unrecoverable capture error; immediately fall back to `spring-drop`.
    Failed(&'static str),
}

/// Captures a 1x offscreen RGBA8 premultiplied snapshot of `child` using GTK4's active
/// renderer (compatible with both Vulkan and OpenGL GSK renderers).
///
/// Uses `parent.snapshot_child(child, ...)` and `child.compute_bounds(parent)` so the
/// captured region matches the full **CSS border box** (border + padding + content) instead
/// of GTK4's smaller inner content box returned by `child.width()`/`child.height()`.
pub fn capture_widget_rgba(
    parent: &gtk4::Widget,
    child: &gtk4::Widget,
) -> Result<CapturedTexture, CaptureError> {
    if !child.is_mapped() || !parent.is_mapped() {
        return Err(CaptureError::NotReady("unmapped"));
    }

    // `child.compute_bounds(parent)` returns the full border box (border + padding + content);
    // `child.width()` / `child.height()` omit CSS padding & borders and crop the right/bottom!
    let Some(bounds) = child.compute_bounds(parent) else {
        return Err(CaptureError::NotReady("no-bounds"));
    };
    let (ox, oy, bw, bh) = (bounds.x(), bounds.y(), bounds.width(), bounds.height());
    if bw <= 0.0 || bh <= 0.0 {
        return Err(CaptureError::NotReady("zero-bounds"));
    }
    let w = bw.ceil() as i32;
    let h = bh.ceil() as i32;
    if w <= 0 || h <= 0 {
        return Err(CaptureError::NotReady("zero-size"));
    }

    let Some(renderer) = child.native().and_then(|n| n.renderer()) else {
        return Err(CaptureError::NotReady("no-renderer"));
    };
    let scale = child.scale_factor().max(1);
    let tex_w = w.saturating_mul(scale);
    let tex_h = h.saturating_mul(scale);

    let snapshot = gtk4::Snapshot::new();
    if scale > 1 {
        snapshot.scale(scale as f32, scale as f32);
    }
    if ox.abs() > 0.01 || oy.abs() > 0.01 {
        snapshot.translate(&graphene::Point::new(-ox, -oy));
    }
    parent.snapshot_child(child, &snapshot);
    let Some(node) = snapshot.to_node() else {
        return Err(CaptureError::NotReady("empty-node"));
    };

    let viewport = graphene::Rect::new(0.0, 0.0, tex_w as f32, tex_h as f32);
    let texture = renderer.render_texture(&node, Some(&viewport));
    let actual_w = texture.width();
    let actual_h = texture.height();
    if actual_w <= 0 || actual_h <= 0 {
        return Err(CaptureError::Failed("zero-texture"));
    }

    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
    let (bytes, stride) = downloader.download_bytes();

    let row_bytes = (actual_w as usize).saturating_mul(4);
    let rgba = if stride == row_bytes {
        bytes.to_vec()
    } else {
        let mut tight = Vec::with_capacity(row_bytes.saturating_mul(actual_h as usize));
        let slice = bytes.as_ref();
        for row in 0..(actual_h as usize) {
            let start = row.saturating_mul(stride);
            let end = start.saturating_add(row_bytes);
            if end <= slice.len() {
                tight.extend_from_slice(&slice[start..end]);
            }
        }
        tight
    };

    if rgba.len() < row_bytes.saturating_mul(actual_h as usize) {
        return Err(CaptureError::Failed("short-rgba"));
    }

    Ok(CapturedTexture {
        tex_width: actual_w,
        tex_height: actual_h,
        logical_size: (w as f32, h as f32),
        rgba,
    })
}

struct TransientInner {
    runner: Option<GlRunner>,
    pending_upload: Option<(String, String, CapturedTexture)>,
    uniforms: ShaderUniforms,
    failed: bool,
    on_error: Option<Rc<dyn Fn(String)>>,
}

/// Short-lived `gtk4::GLArea` host that lives strictly for the duration of a single
/// open or close shader transition, then deletes all GL resources and unparents itself.
#[derive(Clone)]
pub struct TransientShaderView {
    gl_area: gtk4::GLArea,
    inner: Rc<RefCell<TransientInner>>,
    disposed: Rc<Cell<bool>>,
}

impl TransientShaderView {
    pub fn new(
        shader_source: String,
        shader_label: String,
        captured: CapturedTexture,
        initial_uniforms: ShaderUniforms,
        on_error: impl Fn(String) + 'static,
    ) -> Self {
        let gl_area = gtk4::GLArea::new();
        gl_area.set_has_depth_buffer(false);
        gl_area.set_has_stencil_buffer(false);
        gl_area.set_auto_render(false);
        gl_area.set_can_target(false);
        gl_area.set_can_focus(false);
        gl_area.set_hexpand(true);
        gl_area.set_vexpand(true);

        let inner = Rc::new(RefCell::new(TransientInner {
            runner: None,
            pending_upload: Some((shader_source, shader_label, captured)),
            uniforms: initial_uniforms,
            failed: false,
            on_error: Some(Rc::new(on_error)),
        }));
        let disposed = Rc::new(Cell::new(false));
        ACTIVE_GL_AREAS.with(|c| c.set(c.get().saturating_add(1)));

        // Compile shader & upload texture once the GL context is ready on realize.
        {
            let inner_realize = Rc::clone(&inner);
            let disposed_r = Rc::clone(&disposed);
            gl_area.connect_realize(move |area| {
                if disposed_r.get() {
                    return;
                }
                area.make_current();
                if let Some(err) = area.error() {
                    trigger_error(&inner_realize, format!("GLArea realize error: {err}"));
                    return;
                }
                let uses_es = area.context().is_some_and(|ctx| ctx.uses_es());
                let pending = inner_realize
                    .try_borrow_mut()
                    .ok()
                    .and_then(|mut g| g.pending_upload.take());
                let Some((src, label, cap)) = pending else {
                    return;
                };
                match GlRunner::new(&src, &label, uses_es, cap.tex_width, cap.tex_height, &cap.rgba)
                {
                    Ok(runner) => {
                        if let Ok(mut g) = inner_realize.try_borrow_mut() {
                            g.runner = Some(runner);
                        }
                    }
                    Err(err) => {
                        trigger_error(&inner_realize, err);
                    }
                }
            });
        }

        // Render current uniforms into the GLArea framebuffer.
        {
            let inner_render = Rc::clone(&inner);
            let disposed_r = Rc::clone(&disposed);
            gl_area.connect_render(move |_area, _ctx| {
                if disposed_r.get() {
                    return gtk4::glib::Propagation::Stop;
                }
                if let Ok(guard) = inner_render.try_borrow()
                    && !guard.failed
                    && let Some(runner) = guard.runner.as_ref()
                {
                    runner.render(guard.uniforms);
                }
                gtk4::glib::Propagation::Stop
            });
        }

        // Always delete GL texture, program, and VAO when unrealizing.
        {
            let inner_un = Rc::clone(&inner);
            gl_area.connect_unrealize(move |area| {
                area.make_current();
                if let Ok(mut guard) = inner_un.try_borrow_mut() {
                    guard.pending_upload = None;
                    if let Some(mut runner) = guard.runner.take() {
                        runner.destroy();
                    }
                }
            });
        }

        Self {
            gl_area,
            inner,
            disposed,
        }
    }

    pub fn widget(&self) -> &gtk4::GLArea {
        &self.gl_area
    }

    pub fn update_uniforms(&self, uniforms: ShaderUniforms) {
        if self.disposed.get() {
            return;
        }
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            if guard.failed {
                return;
            }
            guard.uniforms = uniforms;
        }
        self.gl_area.queue_render();
    }

    /// Deterministically deletes GL resources and detaches the `GLArea` from its parent widget.
    pub fn teardown(&self) {
        if self.disposed.replace(true) {
            return;
        }
        ACTIVE_GL_AREAS.with(|c| c.set(c.get().saturating_sub(1)));
        if self.gl_area.is_realized() {
            self.gl_area.make_current();
        }
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.pending_upload = None;
            guard.on_error = None;
            if let Some(mut runner) = guard.runner.take() {
                runner.destroy();
            }
        }
        if self.gl_area.parent().is_some() {
            self.gl_area.unparent();
        }
    }
}

fn trigger_error(inner: &Rc<RefCell<TransientInner>>, msg: String) {
    eprintln!("shellie: shader error (fallback ke spring-drop):\n{msg}");
    let summary = msg.lines().next().unwrap_or(msg.as_str()).trim().to_owned();
    let cb = {
        let Ok(mut guard) = inner.try_borrow_mut() else {
            return;
        };
        if guard.failed {
            return;
        }
        guard.failed = true;
        guard.pending_upload = None;
        guard.on_error.take()
    };
    if let Some(cb) = cb {
        cb(summary);
    }
}
