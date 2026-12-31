use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// Serializes headless surfaceless EGL compilation & global GL counter checks across threads.
static HEADLESS_EGL_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub(crate) fn lock_headless_egl() -> std::sync::MutexGuard<'static, ()> {
    HEADLESS_EGL_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

use glow::HasContext;

/// Process-wide live GL resource counters so tests & audits can prove zero texture/program leaks.
static ACTIVE_TEXTURES: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_PROGRAMS: AtomicUsize = AtomicUsize::new(0);

#[allow(dead_code)]
pub fn active_gl_counts() -> (usize, usize) {
    (
        ACTIVE_TEXTURES.load(Ordering::Relaxed),
        ACTIVE_PROGRAMS.load(Ordering::Relaxed),
    )
}

#[derive(Debug, Clone, Copy)]
pub struct ShaderUniforms {
    pub progress: f32,
    pub size: (f32, f32),
    pub time: f32,
    pub direction: i32,
    pub origin: (f32, f32),
}

const FRAG_HEADER_ES: &str = "\
#version 300 es
precision highp float;
in vec2 v_uv;
out vec4 frag_color;
uniform sampler2D u_texture;
uniform float u_progress;
uniform vec2 u_size;
uniform float u_time;
uniform int u_direction;
uniform vec2 u_origin;
";

const FRAG_HEADER_CORE: &str = "\
#version 330 core
in vec2 v_uv;
out vec4 frag_color;
uniform sampler2D u_texture;
uniform float u_progress;
uniform vec2 u_size;
uniform float u_time;
uniform int u_direction;
uniform vec2 u_origin;
";

const FRAG_FOOTER: &str = "\nvoid main() {\n    frag_color = transition_color(v_uv);\n}\n";

const VERT_SRC_ES: &str = "\
#version 300 es
precision highp float;
out vec2 v_uv;
void main() {
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
    v_uv = vec2((pos.x + 1.0) * 0.5, (1.0 - pos.y) * 0.5);
    gl_Position = vec4(pos, 0.0, 1.0);
}
";

const VERT_SRC_CORE: &str = "\
#version 330 core
out vec2 v_uv;
void main() {
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
    v_uv = vec2((pos.x + 1.0) * 0.5, (1.0 - pos.y) * 0.5);
    gl_Position = vec4(pos, 0.0, 1.0);
}
";

/// Wraps a user `vec4 transition_color(vec2 uv)` snippet into a full GLES 3.0 or GL 3.3
/// fragment shader and returns `(full_source, header_line_count)` for exact error line mapping.
pub fn wrap_fragment_shader(user_snippet: &str, uses_es: bool) -> (String, usize) {
    let header = if uses_es {
        FRAG_HEADER_ES
    } else {
        FRAG_HEADER_CORE
    };
    let header_lines = header.lines().count();
    let mut full = String::with_capacity(header.len() + user_snippet.len() + FRAG_FOOTER.len() + 2);
    full.push_str(header);
    full.push_str(user_snippet);
    full.push_str(FRAG_FOOTER);
    (full, header_lines)
}

/// Maps driver GLSL compiler log lines (e.g., `0:14(5): error: ...` or `ERROR: 0:14: ...`)
/// back to the user's `.glsl` file line numbers by subtracting `header_lines`.
pub fn format_glsl_error_log(shader_label: &str, raw_log: &str, header_lines: usize) -> String {
    let mut out = String::new();
    for line in raw_log.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(mapped) = remap_line_number(trimmed, header_lines) {
            out.push_str(&format!("  [{shader_label}] {mapped}\n"));
        } else {
            out.push_str(&format!("  [{shader_label}] {trimmed}\n"));
        }
    }
    if out.is_empty() {
        format!("  [{shader_label}] unknown GLSL compile error")
    } else {
        out.trim_end().to_owned()
    }
}

fn remap_line_number(line: &str, header_lines: usize) -> Option<String> {
    // Common Mesa/NVIDIA formats: "0:18(5): error: ..." or "ERROR: 0:18: ..."
    let idx = line.find("0:")?;
    let after = &line[idx + 2..];
    let digits_len = after.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    let raw_line: usize = after[..digits_len].parse().ok()?;
    let user_line = raw_line.saturating_sub(header_lines).max(1);
    let prefix = &line[..idx];
    let suffix = &after[digits_len..];
    Some(format!("{prefix}baris {user_line}{suffix}"))
}

type EglGetProcAddressFn = unsafe extern "C" fn(*const c_char) -> *const c_void;

struct GlProcLoader {
    egl_get_proc: Option<EglGetProcAddressFn>,
    gles_lib: *mut c_void,
    gl_lib: *mut c_void,
    epoxy_lib: *mut c_void,
}

// SAFETY: Dynamic library handles and `eglGetProcAddress` function pointer are immutable
// process-wide symbols resolved once and never unloaded.
unsafe impl Send for GlProcLoader {}
unsafe impl Sync for GlProcLoader {}

static CACHED_LOADER: OnceLock<Result<GlProcLoader, String>> = OnceLock::new();

impl GlProcLoader {
    fn global() -> Result<&'static Self, String> {
        CACHED_LOADER
            .get_or_init(|| unsafe { Self::init() })
            .as_ref()
            .map_err(Clone::clone)
    }

    unsafe fn init() -> Result<Self, String> {
        let dlopen_any = |names: &[&str]| -> *mut c_void {
            for name in names {
                if let Ok(c) = CString::new(*name) {
                    let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_LAZY | libc::RTLD_NOLOAD) };
                    if !h.is_null() {
                        return h;
                    }
                    let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_LAZY) };
                    if !h.is_null() {
                        return h;
                    }
                }
            }
            std::ptr::null_mut()
        };

        let epoxy_lib = dlopen_any(&["libepoxy.so.0", "libepoxy.so"]);
        let egl_lib = dlopen_any(&["libEGL.so.1", "libEGL.so"]);
        let gles_lib = dlopen_any(&["libGLESv2.so.2", "libGLESv2.so"]);
        let gl_lib = dlopen_any(&["libGL.so.1", "libOpenGL.so.0"]);

        let mut egl_get_proc: Option<EglGetProcAddressFn> = None;
        if !egl_lib.is_null() {
            let sym = CString::new("eglGetProcAddress").unwrap();
            let ptr = unsafe { libc::dlsym(egl_lib, sym.as_ptr()) };
            if !ptr.is_null() {
                egl_get_proc = Some(unsafe {
                    std::mem::transmute::<*mut c_void, EglGetProcAddressFn>(ptr)
                });
            }
        }

        if egl_get_proc.is_none() && gles_lib.is_null() && gl_lib.is_null() && epoxy_lib.is_null() {
            return Err("tidak dapat memuat libEGL / libGL / libepoxy".to_owned());
        }

        Ok(Self {
            egl_get_proc,
            gles_lib,
            gl_lib,
            epoxy_lib,
        })
    }

    unsafe fn get_proc(&self, c_name: &CStr, uses_es: bool) -> *const c_void {
        if let Some(f) = self.egl_get_proc {
            let p = unsafe { f(c_name.as_ptr()) };
            if !p.is_null() {
                return p;
            }
        }
        let primary = if uses_es { self.gles_lib } else { self.gl_lib };
        let secondary = if uses_es { self.gl_lib } else { self.gles_lib };
        for handle in [primary, secondary] {
            if !handle.is_null() {
                let p = unsafe { libc::dlsym(handle, c_name.as_ptr()) };
                if !p.is_null() {
                    return p.cast_const();
                }
            }
        }
        if !self.epoxy_lib.is_null()
            && let Ok(name_str) = c_name.to_str()
            && let Ok(epoxy_sym) = CString::new(format!("epoxy_{name_str}"))
        {
            // libepoxy exports function pointers as data symbols (`void (*epoxy_glFoo)(...)`).
            let slot = unsafe { libc::dlsym(self.epoxy_lib, epoxy_sym.as_ptr()) };
            if !slot.is_null() {
                let target = unsafe { *(slot as *const *const c_void) };
                if !target.is_null() {
                    return target;
                }
            }
        }
        std::ptr::null()
    }
}

/// Manages the OpenGL/GLES3 program, VAO, and panel snapshot texture for one transient transition.
/// Call [`GlRunner::destroy`] while the GL context is current to deterministically free GPU memory.
pub struct GlRunner {
    gl: glow::Context,
    vao: Option<glow::VertexArray>,
    program: Option<glow::Program>,
    texture: Option<glow::Texture>,
    loc_texture: Option<glow::UniformLocation>,
    loc_progress: Option<glow::UniformLocation>,
    loc_size: Option<glow::UniformLocation>,
    loc_time: Option<glow::UniformLocation>,
    loc_direction: Option<glow::UniformLocation>,
    loc_origin: Option<glow::UniformLocation>,
}

impl GlRunner {
    /// Initializes a GL context via `libEGL`/`libepoxy`, compiles the shader, and uploads
    /// the premultiplied RGBA8 panel snapshot to a 2D texture.
    pub fn new(
        user_snippet: &str,
        shader_label: &str,
        uses_es: bool,
        tex_width: i32,
        tex_height: i32,
        rgba_bytes: &[u8],
    ) -> Result<Self, String> {
        let loader = GlProcLoader::global()?;
        let gl =
            unsafe { glow::Context::from_loader_function_cstr(|name| loader.get_proc(name, uses_es)) };

        let vert_src = if uses_es { VERT_SRC_ES } else { VERT_SRC_CORE };
        let (frag_src, header_lines) = wrap_fragment_shader(user_snippet, uses_es);

        unsafe {
            let vao = gl
                .create_vertex_array()
                .map_err(|e| format!("glCreateVertexArray gagal: {e}"))?;

            let program = match compile_program(&gl, vert_src, &frag_src, shader_label, header_lines)
            {
                Ok(p) => p,
                Err(err) => {
                    gl.delete_vertex_array(vao);
                    return Err(err);
                }
            };
            ACTIVE_PROGRAMS.fetch_add(1, Ordering::Relaxed);

            let texture = match upload_rgba_texture(&gl, tex_width, tex_height, rgba_bytes) {
                Ok(t) => t,
                Err(err) => {
                    gl.delete_program(program);
                    ACTIVE_PROGRAMS.fetch_sub(1, Ordering::Relaxed);
                    gl.delete_vertex_array(vao);
                    return Err(err);
                }
            };
            ACTIVE_TEXTURES.fetch_add(1, Ordering::Relaxed);

            let loc_texture = gl.get_uniform_location(program, "u_texture");
            let loc_progress = gl.get_uniform_location(program, "u_progress");
            let loc_size = gl.get_uniform_location(program, "u_size");
            let loc_time = gl.get_uniform_location(program, "u_time");
            let loc_direction = gl.get_uniform_location(program, "u_direction");
            let loc_origin = gl.get_uniform_location(program, "u_origin");

            Ok(Self {
                gl,
                vao: Some(vao),
                program: Some(program),
                texture: Some(texture),
                loc_texture,
                loc_progress,
                loc_size,
                loc_time,
                loc_direction,
                loc_origin,
            })
        }
    }

    /// Renders a single transition frame into the currently bound `GLArea` framebuffer.
    pub fn render(&self, uniforms: ShaderUniforms) {
        let (Some(program), Some(texture), Some(vao)) = (self.program, self.texture, self.vao)
        else {
            return;
        };

        unsafe {
            self.gl.disable(glow::DEPTH_TEST);
            self.gl.disable(glow::CULL_FACE);
            self.gl.disable(glow::BLEND);
            self.gl.clear_color(0.0, 0.0, 0.0, 0.0);
            self.gl.clear(glow::COLOR_BUFFER_BIT);

            self.gl.use_program(Some(program));
            self.gl.active_texture(glow::TEXTURE0);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));

            if let Some(loc) = &self.loc_texture {
                self.gl.uniform_1_i32(Some(loc), 0);
            }
            if let Some(loc) = &self.loc_progress {
                self.gl.uniform_1_f32(Some(loc), uniforms.progress);
            }
            if let Some(loc) = &self.loc_size {
                self.gl
                    .uniform_2_f32(Some(loc), uniforms.size.0, uniforms.size.1);
            }
            if let Some(loc) = &self.loc_time {
                self.gl.uniform_1_f32(Some(loc), uniforms.time);
            }
            if let Some(loc) = &self.loc_direction {
                self.gl.uniform_1_i32(Some(loc), uniforms.direction);
            }
            if let Some(loc) = &self.loc_origin {
                self.gl
                    .uniform_2_f32(Some(loc), uniforms.origin.0, uniforms.origin.1);
            }

            self.gl.bind_vertex_array(Some(vao));
            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
            self.gl.bind_vertex_array(None);
            self.gl.bind_texture(glow::TEXTURE_2D, None);
            self.gl.use_program(None);
        }
    }

    /// Explicitly deletes the GL texture, shader program, and VAO while the context is current.
    pub fn destroy(&mut self) {
        unsafe {
            if let Some(tex) = self.texture.take() {
                self.gl.delete_texture(tex);
                ACTIVE_TEXTURES.fetch_sub(1, Ordering::Relaxed);
            }
            if let Some(prog) = self.program.take() {
                self.gl.delete_program(prog);
                ACTIVE_PROGRAMS.fetch_sub(1, Ordering::Relaxed);
            }
            if let Some(vao) = self.vao.take() {
                self.gl.delete_vertex_array(vao);
            }
        }
    }
}

unsafe fn compile_program(
    gl: &glow::Context,
    vert_src: &str,
    frag_src: &str,
    shader_label: &str,
    header_lines: usize,
) -> Result<glow::Program, String> {
    let vs = unsafe { gl.create_shader(glow::VERTEX_SHADER) }
        .map_err(|e| format!("create vertex shader gagal: {e}"))?;
    unsafe {
        gl.shader_source(vs, vert_src);
        gl.compile_shader(vs);
        if !gl.get_shader_compile_status(vs) {
            let log = gl.get_shader_info_log(vs);
            gl.delete_shader(vs);
            return Err(format!("vertex shader error:\n{log}"));
        }
    }

    let fs = match unsafe { gl.create_shader(glow::FRAGMENT_SHADER) } {
        Ok(s) => s,
        Err(e) => {
            unsafe { gl.delete_shader(vs) };
            return Err(format!("create fragment shader gagal: {e}"));
        }
    };
    unsafe {
        gl.shader_source(fs, frag_src);
        gl.compile_shader(fs);
        if !gl.get_shader_compile_status(fs) {
            let log = gl.get_shader_info_log(fs);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            return Err(format!(
                "fragment shader compile error:\n{}",
                format_glsl_error_log(shader_label, &log, header_lines)
            ));
        }
    }

    let program = match unsafe { gl.create_program() } {
        Ok(p) => p,
        Err(e) => {
            unsafe {
                gl.delete_shader(vs);
                gl.delete_shader(fs);
            }
            return Err(format!("create GL program gagal: {e}"));
        }
    };

    unsafe {
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);
        gl.detach_shader(program, vs);
        gl.detach_shader(program, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("shader link error ({shader_label}):\n{log}"));
        }
    }

    Ok(program)
}

unsafe fn upload_rgba_texture(
    gl: &glow::Context,
    width: i32,
    height: i32,
    rgba_bytes: &[u8],
) -> Result<glow::Texture, String> {
    let expected = (width.max(0) as usize)
        .saturating_mul(height.max(0) as usize)
        .saturating_mul(4);
    if width <= 0 || height <= 0 || rgba_bytes.len() < expected {
        return Err(format!(
            "ukuran tekstur snapshot tidak valid ({width}x{height}, {} bytes)",
            rgba_bytes.len()
        ));
    }

    let tex = unsafe { gl.create_texture() }
        .map_err(|e| format!("glGenTextures gagal: {e}"))?;
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            width,
            height,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&rgba_bytes[..expected])),
        );
        gl.bind_texture(glow::TEXTURE_2D, None);
    }
    Ok(tex)
}

/// Attempts real OpenGL ES 3.0 shader compilation against a transient Mesa surfaceless EGL
/// context (used by `shellie validate` to catch GLSL syntax/type errors offline).
/// Returns `None` if surfaceless EGL is unavailable on the host, or `Some(Ok(()))` / `Some(Err(log))`.
pub fn try_compile_headless_gles3(
    user_snippet: &str,
    shader_label: &str,
) -> Option<Result<(), String>> {
    let _egl_guard = HEADLESS_EGL_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    try_compile_headless_gles3_unlocked(user_snippet, shader_label)
}

fn try_compile_headless_gles3_unlocked(
    user_snippet: &str,
    shader_label: &str,
) -> Option<Result<(), String>> {
    const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31DD;
    const EGL_SURFACE_TYPE: i32 = 0x3033;
    const EGL_PBUFFER_BIT: i32 = 0x0001;
    const EGL_RENDERABLE_TYPE: i32 = 0x3040;
    const EGL_OPENGL_ES3_BIT: i32 = 0x0040;
    const EGL_RED_SIZE: i32 = 0x3024;
    const EGL_GREEN_SIZE: i32 = 0x3023;
    const EGL_BLUE_SIZE: i32 = 0x3022;
    const EGL_ALPHA_SIZE: i32 = 0x3021;
    const EGL_NONE: i32 = 0x3038;
    const EGL_CONTEXT_MAJOR_VERSION: i32 = 0x3098;
    const EGL_CONTEXT_MINOR_VERSION: i32 = 0x30FB;
    const EGL_OPENGL_ES_API: u32 = 0x30A0;
    const EGL_WIDTH: i32 = 0x3057;
    const EGL_HEIGHT: i32 = 0x3056;

    type EglGetPlatformDisplay =
        unsafe extern "C" fn(u32, *mut c_void, *const isize) -> *mut c_void;
    type EglInitialize = unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> u32;
    type EglBindApi = unsafe extern "C" fn(u32) -> u32;
    type EglChooseConfig =
        unsafe extern "C" fn(*mut c_void, *const i32, *mut *mut c_void, i32, *mut i32) -> u32;
    type EglCreatePbufferSurface =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *const i32) -> *mut c_void;
    type EglCreateContext =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const i32) -> *mut c_void;
    type EglMakeCurrent =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> u32;
    type EglDestroySurface = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
    type EglDestroyContext = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
    type EglTerminate = unsafe extern "C" fn(*mut c_void) -> u32;

    unsafe {
        let egl_name = CString::new("libEGL.so.1").ok()?;
        let egl = libc::dlopen(egl_name.as_ptr(), libc::RTLD_LAZY);
        if egl.is_null() {
            return None;
        }
        macro_rules! load_egl {
            ($sym:literal, $ty:ty) => {{
                let c = CString::new($sym).ok()?;
                let p = libc::dlsym(egl, c.as_ptr());
                if p.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut c_void, $ty>(p)
            }};
        }

        let get_platform_display = load_egl!("eglGetPlatformDisplay", EglGetPlatformDisplay);
        let initialize = load_egl!("eglInitialize", EglInitialize);
        let bind_api = load_egl!("eglBindAPI", EglBindApi);
        let choose_config = load_egl!("eglChooseConfig", EglChooseConfig);
        let create_pbuffer = load_egl!("eglCreatePbufferSurface", EglCreatePbufferSurface);
        let create_context = load_egl!("eglCreateContext", EglCreateContext);
        let make_current = load_egl!("eglMakeCurrent", EglMakeCurrent);
        let destroy_surface = load_egl!("eglDestroySurface", EglDestroySurface);
        let destroy_context = load_egl!("eglDestroyContext", EglDestroyContext);
        let terminate = load_egl!("eglTerminate", EglTerminate);

        let display = get_platform_display(
            EGL_PLATFORM_SURFACELESS_MESA,
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if display.is_null() {
            return None;
        }
        let (mut maj, mut min) = (0, 0);
        if initialize(display, &mut maj, &mut min) == 0 {
            return None;
        }
        if bind_api(EGL_OPENGL_ES_API) == 0 {
            terminate(display);
            return None;
        }

        let cfg_attrs = [
            EGL_SURFACE_TYPE,
            EGL_PBUFFER_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES3_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_ALPHA_SIZE,
            8,
            EGL_NONE,
        ];
        let mut cfg: *mut c_void = std::ptr::null_mut();
        let mut num_cfg = 0;
        if choose_config(display, cfg_attrs.as_ptr(), &mut cfg, 1, &mut num_cfg) == 0
            || num_cfg == 0
        {
            terminate(display);
            return None;
        }

        let pbuf_attrs = [EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE];
        let surface = create_pbuffer(display, cfg, pbuf_attrs.as_ptr());
        let ctx_attrs = [
            EGL_CONTEXT_MAJOR_VERSION,
            3,
            EGL_CONTEXT_MINOR_VERSION,
            0,
            EGL_NONE,
        ];
        let ctx = create_context(display, cfg, std::ptr::null_mut(), ctx_attrs.as_ptr());
        if surface.is_null() || ctx.is_null() || make_current(display, surface, surface, ctx) == 0 {
            if !ctx.is_null() {
                destroy_context(display, ctx);
            }
            if !surface.is_null() {
                destroy_surface(display, surface);
            }
            terminate(display);
            return None;
        }

        let rgba = [255u8; 4 * 4 * 4];
        let res = match GlRunner::new(user_snippet, shader_label, true, 4, 4, &rgba) {
            Ok(mut runner) => {
                runner.destroy();
                Ok(())
            }
            Err(err) => Err(err),
        };

        make_current(
            display,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        destroy_context(display, ctx);
        destroy_surface(display, surface);
        terminate(display);
        Some(res)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_fragment_shader_for_gles3_and_gl33_with_exact_header_lines() {
        let snippet = "vec4 transition_color(vec2 uv) { return texture(u_texture, uv); }";
        let (es_src, es_lines) = wrap_fragment_shader(snippet, true);
        assert!(es_src.starts_with("#version 300 es\nprecision highp float;\n"));
        assert!(es_src.contains("uniform sampler2D u_texture;"));
        assert!(es_src.contains("void main()"));
        assert_eq!(es_lines, 10);

        let (core_src, core_lines) = wrap_fragment_shader(snippet, false);
        assert!(core_src.starts_with("#version 330 core\n"));
        assert_eq!(core_lines, 9);
    }

    #[test]
    fn remaps_driver_glsl_error_line_numbers_to_user_file() {
        let log = "0:16(12): error: undeclared identifier `foo'\nERROR: 0:20: syntax error";
        let formatted = format_glsl_error_log("custom.glsl", log, 10);
        assert!(formatted.contains("baris 6(12): error: undeclared identifier"));
        assert!(formatted.contains("baris 10: syntax error"));
    }

    #[test]
    fn all_four_builtin_shaders_wrap_cleanly_for_gles3_and_gl33() {
        let names = [
            "genie-up.glsl",
            "pixel-dissolve.glsl",
            "crt-collapse.glsl",
            "soft-wipe.glsl",
            "silk-bloom.glsl",
            "pop-burst.glsl",
        ];
        for name in names {
            let src = super::super::builtins::get_builtin(name).unwrap();
            assert!(src.contains("vec4 transition_color(vec2 uv)"));
            for uses_es in [true, false] {
                let (wrapped, _) = wrap_fragment_shader(src, uses_es);
                for uniform in [
                    "u_texture",
                    "u_progress",
                    "u_size",
                    "u_time",
                    "u_direction",
                    "u_origin",
                ] {
                    assert!(wrapped.contains(uniform), "{name} missing {uniform}");
                }
            }
        }
        assert_eq!(active_gl_counts(), (0, 0));
    }

    #[test]
    fn resolves_core_gl_symbols_from_system_libraries() {
        let loader = GlProcLoader::global().expect("system GL/EGL loader");
        let sym = CString::new("glCreateShader").unwrap();
        let ptr = unsafe { loader.get_proc(&sym, false) };
        assert!(!ptr.is_null(), "glCreateShader must resolve cleanly");
    }

    /// Runs real OpenGL ES 3.0 compilation, rendering, error-line mapping, and 10x open/close
    /// zero-leak verification against Mesa surfaceless EGL when available on the host.
    #[test]
    fn compiles_all_builtins_and_verifies_zero_gl_leaks_across_10_cycles() {
        let _egl_guard = lock_headless_egl();
        const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31DD;
        const EGL_SURFACE_TYPE: i32 = 0x3033;
        const EGL_PBUFFER_BIT: i32 = 0x0001;
        const EGL_RENDERABLE_TYPE: i32 = 0x3040;
        const EGL_OPENGL_ES3_BIT: i32 = 0x0040;
        const EGL_RED_SIZE: i32 = 0x3024;
        const EGL_GREEN_SIZE: i32 = 0x3023;
        const EGL_BLUE_SIZE: i32 = 0x3022;
        const EGL_ALPHA_SIZE: i32 = 0x3021;
        const EGL_NONE: i32 = 0x3038;
        const EGL_CONTEXT_MAJOR_VERSION: i32 = 0x3098;
        const EGL_CONTEXT_MINOR_VERSION: i32 = 0x30FB;
        const EGL_OPENGL_ES_API: u32 = 0x30A0;
        const EGL_WIDTH: i32 = 0x3057;
        const EGL_HEIGHT: i32 = 0x3056;

        type EglGetPlatformDisplay =
            unsafe extern "C" fn(u32, *mut c_void, *const isize) -> *mut c_void;
        type EglInitialize = unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> u32;
        type EglBindApi = unsafe extern "C" fn(u32) -> u32;
        type EglChooseConfig =
            unsafe extern "C" fn(*mut c_void, *const i32, *mut *mut c_void, i32, *mut i32) -> u32;
        type EglCreatePbufferSurface =
            unsafe extern "C" fn(*mut c_void, *mut c_void, *const i32) -> *mut c_void;
        type EglCreateContext =
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const i32) -> *mut c_void;
        type EglMakeCurrent =
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> u32;
        type EglDestroySurface = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
        type EglDestroyContext = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
        type EglTerminate = unsafe extern "C" fn(*mut c_void) -> u32;

        unsafe {
            let egl_name = CString::new("libEGL.so.1").unwrap();
            let egl = libc::dlopen(egl_name.as_ptr(), libc::RTLD_LAZY);
            if egl.is_null() {
                return;
            }
            macro_rules! load_egl {
                ($sym:literal, $ty:ty) => {{
                    let c = CString::new($sym).unwrap();
                    let p = libc::dlsym(egl, c.as_ptr());
                    if p.is_null() {
                        return;
                    }
                    std::mem::transmute::<*mut c_void, $ty>(p)
                }};
            }

            let get_platform_display = load_egl!("eglGetPlatformDisplay", EglGetPlatformDisplay);
            let initialize = load_egl!("eglInitialize", EglInitialize);
            let bind_api = load_egl!("eglBindAPI", EglBindApi);
            let choose_config = load_egl!("eglChooseConfig", EglChooseConfig);
            let create_pbuffer = load_egl!("eglCreatePbufferSurface", EglCreatePbufferSurface);
            let create_context = load_egl!("eglCreateContext", EglCreateContext);
            let make_current = load_egl!("eglMakeCurrent", EglMakeCurrent);
            let destroy_surface = load_egl!("eglDestroySurface", EglDestroySurface);
            let destroy_context = load_egl!("eglDestroyContext", EglDestroyContext);
            let terminate = load_egl!("eglTerminate", EglTerminate);

            let display = get_platform_display(
                EGL_PLATFORM_SURFACELESS_MESA,
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if display.is_null() {
                return;
            }
            let (mut maj, mut min) = (0, 0);
            if initialize(display, &mut maj, &mut min) == 0 {
                return;
            }
            if bind_api(EGL_OPENGL_ES_API) == 0 {
                terminate(display);
                return;
            }

            let cfg_attrs = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES3_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            let mut cfg: *mut c_void = std::ptr::null_mut();
            let mut num_cfg = 0;
            if choose_config(display, cfg_attrs.as_ptr(), &mut cfg, 1, &mut num_cfg) == 0
                || num_cfg == 0
            {
                terminate(display);
                return;
            }

            let pbuf_attrs = [EGL_WIDTH, 64, EGL_HEIGHT, 64, EGL_NONE];
            let surface = create_pbuffer(display, cfg, pbuf_attrs.as_ptr());
            let ctx_attrs = [
                EGL_CONTEXT_MAJOR_VERSION,
                3,
                EGL_CONTEXT_MINOR_VERSION,
                0,
                EGL_NONE,
            ];
            let ctx = create_context(display, cfg, std::ptr::null_mut(), ctx_attrs.as_ptr());
            if surface.is_null() || ctx.is_null() || make_current(display, surface, surface, ctx) == 0
            {
                if !ctx.is_null() {
                    destroy_context(display, ctx);
                }
                if !surface.is_null() {
                    destroy_surface(display, surface);
                }
                terminate(display);
                return;
            }

            let rgba = vec![200u8; 64 * 64 * 4];
            let builtins = [
                "genie-up.glsl",
                "pixel-dissolve.glsl",
                "crt-collapse.glsl",
                "soft-wipe.glsl",
                "silk-bloom.glsl",
                "pop-burst.glsl",
            ];

            // 1) Broken shader must fail with remapped user line number and zero leaked GL objects.
            let broken = "vec4 transition_color(vec2 uv) {\n    return undeclared_var * uv.x;\n}\n";
            let err = match GlRunner::new(broken, "broken.glsl", true, 64, 64, &rgba) {
                Ok(mut r) => {
                    r.destroy();
                    panic!("broken GLSL must fail to compile");
                }
                Err(e) => e,
            };
            assert!(
                err.contains("[broken.glsl]") && err.contains("baris 2"),
                "expected mapped line 2 in error log, got:\n{err}"
            );
            assert_eq!(active_gl_counts(), (0, 0));

            // 2) 10 full open+close cycles (20 transient GL lifecycles) across all 4 built-in shaders.
            for cycle in 0..10 {
                let name = builtins[cycle % builtins.len()];
                let src = super::super::builtins::get_builtin(name).unwrap();
                for direction in [1, -1] {
                    let mut runner = GlRunner::new(src, name, true, 64, 64, &rgba)
                        .unwrap_or_else(|e| panic!("failed to compile {name}: {e}"));
                    assert_eq!(active_gl_counts(), (1, 1));
                    for step in 0..=4 {
                        let p = step as f32 / 4.0;
                        runner.render(ShaderUniforms {
                            progress: p,
                            size: (64.0, 64.0),
                            time: p * 0.24,
                            direction,
                            origin: (0.85, 0.0),
                        });
                    }
                    assert_eq!(
                        runner.gl.get_error(),
                        glow::NO_ERROR,
                        "GL error occurred while rendering {name}"
                    );
                    runner.destroy();
                    assert_eq!(active_gl_counts(), (0, 0));
                }
            }
            println!(
                "EGL {maj}.{min} surfaceless verified: broken shader line-mapping OK + 10x open/close cycles (20 GL lifecycles), active_gl_counts = {:?}",
                active_gl_counts()
            );

            make_current(
                display,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            destroy_context(display, ctx);
            destroy_surface(display, surface);
            terminate(display);
        }
    }
}
