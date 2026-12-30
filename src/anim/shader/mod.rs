pub mod builtins;
pub mod gl_runner;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::gdk;
use gtk4::graphene;
use gtk4::prelude::*;

pub use builtins::{resolve_shader_source, watch_shader_dirs};
pub use gl_runner::{GlRunner, ShaderUniforms};

/// Captured premultiplied RGBA8 snapshot of a GTK4 child widget.
pub struct CapturedTexture {
    pub tex_width: i32,
    pub tex_height: i32,
    pub logical_size: (f32, f32),
    pub rgba: Vec<u8>,
}

/// Captures a 1x offscreen RGBA8 premultiplied snapshot of `child` using GTK4's active
/// renderer (compatible with both Vulkan and OpenGL GSK renderers).
pub fn capture_widget_rgba(child: &gtk4::Widget) -> Option<CapturedTexture> {
    let w = child.width();
    let h = child.height();
    if w <= 0 || h <= 0 {
        return None;
    }

    let renderer = child.native().and_then(|n| n.renderer())?;
    let scale = child.scale_factor().max(1);
    let tex_w = w.saturating_mul(scale);
    let tex_h = h.saturating_mul(scale);

    let paintable = gtk4::WidgetPaintable::new(Some(child));
    let snapshot = gtk4::Snapshot::new();
    if scale > 1 {
        snapshot.scale(scale as f32, scale as f32);
    }
    paintable.snapshot(&snapshot, f64::from(w), f64::from(h));
    let node = snapshot.to_node()?;

    let viewport = graphene::Rect::new(0.0, 0.0, tex_w as f32, tex_h as f32);
    let texture = renderer.render_texture(&node, Some(&viewport));

    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
    let (bytes, stride) = downloader.download_bytes();

    let row_bytes = (tex_w as usize).saturating_mul(4);
    let rgba = if stride == row_bytes {
        bytes.to_vec()
    } else {
        let mut tight = Vec::with_capacity(row_bytes.saturating_mul(tex_h as usize));
        let slice = bytes.as_ref();
        for row in 0..(tex_h as usize) {
            let start = row.saturating_mul(stride);
            let end = start.saturating_add(row_bytes);
            if end <= slice.len() {
                tight.extend_from_slice(&slice[start..end]);
            }
        }
        tight
    };

    if rgba.len() < row_bytes.saturating_mul(tex_h as usize) {
        return None;
    }

    Some(CapturedTexture {
        tex_width: tex_w,
        tex_height: tex_h,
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
    eprintln!("ashell: shader error (fallback ke spring-drop):\n{msg}");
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
        cb(msg);
    }
}
