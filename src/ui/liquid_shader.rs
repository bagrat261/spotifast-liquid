//! Clean-room MIT GPU shader renderer & Liquid Glass surface primitives built on
//! Spotifast's existing `eframe::egui_glow` + `eframe::glow` OpenGL pipeline.
//!
//! Design goals:
//! - Zero continuous CPU-side Gaussian blur or per-frame texture uploads.
//! - One compact GPU fragment shader shared by Advanced Lyrics and Liquid Glass.
//! - Smoothly crossfaded 4-color dynamic album-art color field with organic domain
//!   warping, frosted depth attenuation, and micro-dithering to eliminate 8-bit banding.
//! - Automatic graceful fallback to an `egui::Mesh` color field in headless/non-GL tests.

use std::sync::{Arc, Mutex, OnceLock};

use eframe::glow::{self, HasContext};
use egui::{Color32, CornerRadius, Painter, Rect, Shape, Stroke, StrokeKind, epaint};

/// Uniform parameters uploaded per-frame to the fluid / liquid-glass GPU shader.
#[derive(Clone, Copy, Debug)]
pub struct FluidShaderParams {
    /// Four smoothly interpolated RGB colors in `[0.0, 1.0]` extracted from album art or palette.
    pub colors: [[f32; 3]; 4],
    /// Monotonic animation phase in seconds (frozen when paused/minimized/low-motion).
    pub time_sec: f32,
    /// `0.0` = immersive dark karaoke fluid, `1.0` = dark Liquid Glass,
    /// `2.0` = light Liquid Glass, `3.0` = OLED true-black aurora glass,
    /// `4.0` = dark karaoke stage with localized cover light.
    pub mode: f32,
    /// Motion / warp amplitude (`0.0..=1.0`, reduced in low-power mode).
    pub warp: f32,
    /// Overall brightness / contrast multiplier so foreground text preserves >= 7:1 contrast.
    pub brightness: f32,
    /// Frosted softness / depth attenuation (`0.0..=1.0`).
    pub frost: f32,
}

impl Default for FluidShaderParams {
    fn default() -> Self {
        Self {
            colors: [
                [0.10, 0.22, 0.36],
                [0.24, 0.14, 0.38],
                [0.08, 0.34, 0.30],
                [0.05, 0.07, 0.12],
            ],
            time_sec: 0.0,
            mode: 0.0,
            warp: 0.75,
            brightness: 0.72,
            frost: 0.65,
        }
    }
}

/// Smoothly interpolates four dynamic album-art colors across track changes so
/// backgrounds transition seamlessly without snapping or flashing.
#[derive(Clone, Debug)]
pub struct AlbumColorAnimator {
    current: [[f32; 3]; 4],
    target: [[f32; 3]; 4],
    last_key: String,
    has_extracted: bool,
    #[cfg(test)]
    monochrome: bool,
    phase_sec: f32,
    last_frame_time: Option<f64>,
}

impl Default for AlbumColorAnimator {
    fn default() -> Self {
        let base = FluidShaderParams::default().colors;
        Self {
            current: base,
            target: base,
            last_key: String::new(),
            has_extracted: false,
            #[cfg(test)]
            monochrome: false,
            phase_sec: 0.0,
            last_frame_time: None,
        }
    }
}

impl AlbumColorAnimator {
    /// Updates target colors from extracted album palette (or theme fallback).
    pub fn set_target_palette(
        &mut self,
        key: &str,
        extracted_rgb: Option<&[[u8; 3]]>,
        fallback_accent: Color32,
        dark: bool,
    ) {
        let extracted = extracted_rgb.filter(|c| !c.is_empty());
        if self.last_key == key && extracted.is_none() {
            return;
        }
        self.last_key = key.to_string();
        self.has_extracted = extracted.is_some();
        // Measure before palette expansion, which adds color even to grey artwork.
        #[cfg(test)]
        {
            self.monochrome = extracted.is_some_and(|colors| {
                colors
                    .iter()
                    .all(|&[r, g, b]| r.max(g).max(b) - r.min(g).min(b) <= 16)
            });
        }
        self.target = derive_four_colors(extracted, fallback_accent, dark);
    }

    #[cfg(test)]
    pub(super) fn monochrome(&self) -> bool {
        self.monochrome
    }

    /// Whether the current target colors come from real extracted track artwork.
    pub fn has_extracted(&self) -> bool {
        self.has_extracted
    }

    /// Advances smooth color crossfade and organic animation phase.
    /// Returns `true` if colors are still converging toward `target`.
    pub fn step(&mut self, ctx_time: f64, animate_motion: bool, low_power: bool) -> bool {
        let dt = self
            .last_frame_time
            .map(|prev| (ctx_time - prev).clamp(0.0, 0.1) as f32)
            .unwrap_or(1.0 / 60.0);
        self.last_frame_time = Some(ctx_time);

        if animate_motion {
            let speed = if low_power { 0.45 } else { 1.0 };
            self.phase_sec = (self.phase_sec + dt * speed) % 10_000.0;
        }

        // Exponential ease toward target colors (~0.75 s settle).
        let alpha = 1.0 - (-dt * 3.8).exp();
        let mut max_diff = 0.0f32;
        for i in 0..4 {
            for c in 0..3 {
                let d = self.target[i][c] - self.current[i][c];
                max_diff = max_diff.max(d.abs());
                self.current[i][c] += d * alpha;
            }
        }
        if max_diff < 0.002 {
            self.current = self.target;
            false
        } else {
            true
        }
    }

    pub fn colors(&self) -> [[f32; 3]; 4] {
        self.current
    }

    pub fn phase_sec(&self) -> f32 {
        self.phase_sec
    }
}

/// Selects the most expressive chromatic color from the leading three buckets
/// of [`AlbumColorAnimator`] so saturated focal hues (for example a bright blue
/// subject on a dark greyish-olive background) beat muddy low-saturation tones.
pub fn select_vibrant_album_rgb(colors: &[[f32; 3]; 4]) -> [f32; 3] {
    let mut best_idx = 0usize;
    let mut best_score = f32::NEG_INFINITY;
    for (idx, &rgb) in colors[..3].iter().enumerate() {
        let hsv = egui::ecolor::Hsva::from_rgb([
            rgb[0].clamp(0.0, 1.0),
            rgb[1].clamp(0.0, 1.0),
            rgb[2].clamp(0.0, 1.0),
        ]);
        let s = hsv.s.clamp(0.0, 1.0);
        let v = hsv.v.clamp(0.0, 1.0);
        let mut score = s * (0.45 + 0.55 * v);
        // Penalize dull muddy olive/brown hues so a genuinely vibrant secondary hue wins.
        let hue_deg = hsv.h * 360.0;
        if (28.0..=88.0).contains(&hue_deg) && s < 0.45 {
            score *= 0.60;
        }
        // Gentle tie-breaker favoring index 0 when saturations are close.
        score += match idx {
            0 => 0.08,
            1 => 0.03,
            _ => 0.0,
        };
        if score > best_score {
            best_score = score;
            best_idx = idx;
        }
    }
    colors[best_idx]
}

/// Converts a normalized RGB triplet `[0.0, 1.0]` from [`AlbumColorAnimator`]
/// into a vibrant, readable tint color while preserving its dominant hue.
pub fn rgb_to_vibrant_tint(rgb: [f32; 3], dark: bool) -> Color32 {
    let r = rgb[0].clamp(0.0, 1.0);
    let g = rgb[1].clamp(0.0, 1.0);
    let b = rgb[2].clamp(0.0, 1.0);
    let mut hsv = egui::ecolor::Hsva::from_rgb([r, g, b]);
    if hsv.s >= 0.28 {
        hsv.s = hsv.s.clamp(0.45, 0.88);
        hsv.v = if dark {
            hsv.v.clamp(0.68, 0.96)
        } else {
            hsv.v.clamp(0.45, 0.80)
        };
    } else if hsv.s > 0.08 {
        // Keep muted/neutral tones restrained instead of turning grey-olive muddy brown.
        hsv.s = hsv.s.min(0.26);
        hsv.v = if dark {
            hsv.v.clamp(0.48, 0.72)
        } else {
            hsv.v.clamp(0.42, 0.72)
        };
    } else {
        hsv.v = if dark {
            hsv.v.clamp(0.48, 0.72)
        } else {
            hsv.v.clamp(0.45, 0.72)
        };
    }
    hsv.a = 1.0;
    Color32::from(hsv)
}

/// Derives 4 harmonious RGB floats from album-art palette buckets (or theme accent fallback).
pub fn derive_four_colors(
    extracted: Option<&[[u8; 3]]>,
    fallback_accent: Color32,
    dark: bool,
) -> [[f32; 3]; 4] {
    let to_f = |[r, g, b]: [u8; 3]| [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
    let clamp_tone = |rgb: [f32; 3], min_l: f32, max_l: f32| -> [f32; 3] {
        let l = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        if l < 0.005 {
            return [min_l, min_l * 1.05, min_l * 1.15];
        }
        let target = l.clamp(min_l, max_l);
        let scale = target / l;
        [
            (rgb[0] * scale).clamp(0.0, 1.0),
            (rgb[1] * scale).clamp(0.0, 1.0),
            (rgb[2] * scale).clamp(0.0, 1.0),
        ]
    };

    let base_accent = [
        fallback_accent.r() as f32 / 255.0,
        fallback_accent.g() as f32 / 255.0,
        fallback_accent.b() as f32 / 255.0,
    ];

    let raw = match extracted {
        Some(cols) if cols.len() >= 3 => [
            to_f(cols[0]),
            to_f(cols[1]),
            to_f(cols[2]),
            cols.get(3).copied().map(to_f).unwrap_or_else(|| {
                let c0 = to_f(cols[0]);
                [c0[0] * 0.45, c0[1] * 0.45, c0[2] * 0.55]
            }),
        ],
        Some(cols) if cols.len() == 2 => {
            let c0 = to_f(cols[0]);
            let c1 = to_f(cols[1]);
            [
                c0,
                c1,
                [(c0[0] + c1[0]) * 0.5, (c0[1] + c1[1]) * 0.5, (c0[2] + c1[2]) * 0.55],
                [c0[0] * 0.35, c0[1] * 0.35, c0[2] * 0.45],
            ]
        }
        Some(cols) if cols.len() == 1 => {
            let c0 = to_f(cols[0]);
            [
                c0,
                [c0[2] * 0.85, c0[0] * 0.75, c0[1] * 0.95],
                [c0[1] * 0.70, c0[2] * 0.90, c0[0] * 0.80],
                [c0[0] * 0.30, c0[1] * 0.32, c0[2] * 0.42],
            ]
        }
        _ => [
            base_accent,
            [base_accent[2] * 0.75 + 0.12, base_accent[0] * 0.55 + 0.08, base_accent[1] * 0.9 + 0.15],
            [base_accent[1] * 0.65 + 0.06, base_accent[2] * 0.8 + 0.10, base_accent[0] * 0.7 + 0.14],
            [0.05, 0.07, 0.11],
        ],
    };

    if dark {
        [
            clamp_tone(raw[0], 0.18, 0.55),
            clamp_tone(raw[1], 0.14, 0.48),
            clamp_tone(raw[2], 0.12, 0.44),
            clamp_tone(raw[3], 0.04, 0.16),
        ]
    } else {
        [
            clamp_tone(raw[0], 0.62, 0.90),
            clamp_tone(raw[1], 0.68, 0.92),
            clamp_tone(raw[2], 0.72, 0.94),
            clamp_tone(raw[3], 0.82, 0.96),
        ]
    }
}

// ---------------------------------------------------------------------------
// Clean-Room OpenGL Fragment Shader via `eframe::egui_glow::CallbackFn`
// ---------------------------------------------------------------------------

struct GlFluidProgram {
    program: glow::Program,
    vao: Option<glow::VertexArray>,
    vbo: glow::Buffer,
    u_time: Option<glow::UniformLocation>,
    u_mode: Option<glow::UniformLocation>,
    u_warp: Option<glow::UniformLocation>,
    u_brightness: Option<glow::UniformLocation>,
    u_frost: Option<glow::UniformLocation>,
    u_c0: Option<glow::UniformLocation>,
    u_c1: Option<glow::UniformLocation>,
    u_c2: Option<glow::UniformLocation>,
    u_c3: Option<glow::UniformLocation>,
}

// Safety: OpenGL handles are only accessed inside the egui_glow paint callback on the GL thread.
unsafe impl Send for GlFluidProgram {}
unsafe impl Sync for GlFluidProgram {}

struct GlProgramCache {
    initialized: bool,
    program: Option<GlFluidProgram>,
}

static FLUID_GL: OnceLock<Mutex<GlProgramCache>> = OnceLock::new();

fn gl_cache() -> &'static Mutex<GlProgramCache> {
    FLUID_GL.get_or_init(|| {
        Mutex::new(GlProgramCache {
            initialized: false,
            program: None,
        })
    })
}

const VERT_SRC_150: &str = r#"#version 150 core
in vec2 a_pos;
out vec2 v_uv;
void main() {
    v_uv = a_pos * 0.5 + 0.5;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAG_SRC_150: &str = r#"#version 150 core
in vec2 v_uv;
out vec4 o_color;

uniform float u_time;
uniform float u_mode;
uniform float u_warp;
uniform float u_brightness;
uniform float u_frost;
uniform vec3 u_c0;
uniform vec3 u_c1;
uniform vec3 u_c2;
uniform vec3 u_c3;

void main() {
    vec2 p = v_uv * 2.0 - 1.0;
    float t = u_time * 0.32;

    // Clean-room multi-harmonic domain warp for fluid organic motion
    vec2 q = p;
    q.x += u_warp * 0.28 * sin(p.y * 2.1 + t * 1.15) + u_warp * 0.14 * cos(p.x * 2.7 - t * 0.85);
    q.y += u_warp * 0.28 * cos(p.x * 1.9 - t * 0.95) + u_warp * 0.14 * sin(p.y * 2.5 + t * 1.05);

    vec2 r = q;
    r.x += u_warp * 0.20 * sin(q.y * 3.1 - t * 0.72 + 1.4);
    r.y += u_warp * 0.20 * cos(q.x * 2.8 + t * 0.64 - 0.9);

    // Four softly orbiting radial lobes anchored to album palette colors
    vec2 p0 = vec2(sin(t * 0.73) * 0.55, cos(t * 0.51) * 0.45);
    vec2 p1 = vec2(cos(t * 0.61 + 2.1) * 0.60, sin(t * 0.47 + 1.2) * 0.50);
    vec2 p2 = vec2(sin(t * 0.43 + 4.0) * 0.50, cos(t * 0.67 + 2.8) * 0.55);
    vec2 p3 = vec2(cos(t * 0.37 - 1.7) * 0.65, sin(t * 0.59 + 3.4) * 0.42);

    float soft = mix(0.58, 1.38, u_frost);
    float w0 = exp(-dot(r - p0, r - p0) / (soft * 0.92));
    float w1 = exp(-dot(r - p1, r - p1) / (soft * 1.05));
    float w2 = exp(-dot(r - p2, r - p2) / (soft * 1.12));
    float w3 = 0.38 + 0.35 * exp(-dot(r - p3, r - p3) / (soft * 1.25));

    float wsum = max(w0 + w1 + w2 + w3, 0.001);
    vec3 col = (u_c0 * w0 + u_c1 * w1 + u_c2 * w2 + u_c3 * w3) / wsum;

    // Gentle Liquid Glass caustic dispersion in glass modes (mode >= 0.5)
    if (u_mode >= 4.5) {
        // Keep the brightest album colour around the artwork, away from the lyrics.
        vec2 light = vec2(-0.56 + 0.13 * sin(t * 0.59), 0.08 + 0.19 * cos(t * 0.72));
        vec2 delta = (p - light + 0.12 * (r - p)) * vec2(1.05, 1.35);
        float halo = exp(-2.35 * dot(delta, delta));
        float silk = 0.5 + 0.5 * sin(2.3 * r.x + 1.65 * r.y + t * 0.68);
        col = col * (0.19 + 0.20 * silk + 0.67 * halo) + u_c0 * (0.16 * halo);
    } else if (u_mode >= 3.5) {
        // Karaoke: keep a soft, drifting pool of light behind the artwork.
        vec2 d = (p + vec2(0.32, 0.03) + 0.12 * r) * vec2(1.3, 1.8);
        float glow = exp(-dot(d, d) * 2.1);
        col *= 0.11 + 0.85 * glow;
    } else if (u_mode >= 2.5) {
        // OLED true-black aurora mode: deep #000000 edges with localized album-art glow
        float core = exp(-dot(p * vec2(0.85, 1.05), p * vec2(0.85, 1.05)) * 1.65);
        float caustic = smoothstep(0.35, 0.95, 0.5 + 0.5 * sin(r.x * 2.6 - r.y * 2.1 + t * 0.85));
        col = col * (0.14 + 0.62 * core + 0.14 * caustic * core);
        col = max(col - vec3(0.025), vec3(0.0));
    } else if (u_mode >= 0.5) {
        float sheen = smoothstep(0.22, 0.95, 0.5 + 0.5 * sin(r.x * 2.4 - r.y * 1.9 + t * 0.9));
        float micro = 0.5 + 0.5 * cos(r.x * 4.2 + r.y * 3.6 - t * 0.65);
        if (u_mode >= 1.5) {
            // Light Liquid Glass variant: airy luminous frost with crisp silk depth
            col = mix(col, vec3(0.965, 0.975, 0.995), 0.34 + 0.14 * sheen + 0.05 * micro);
        } else {
            // Dark Liquid Glass variant: deep obsidian with subtle uniform refractive caustic
            col = col * (0.78 + 0.12 * sheen + 0.04 * micro);
        }
    } else {
        // Immersive karaoke backdrop: gentle radial depth without heavy corner/bottom darkening
        float vignette = mix(1.0, 0.86, clamp(1.0 - v_uv.y, 0.0, 1.0));
        float radial = 1.0 - 0.08 * smoothstep(0.55, 1.55, length(p));
        col *= vignette * radial;
    }

    col *= u_brightness;

    // Triangular subtle micro-dither to prevent 8-bit gradient banding
    float grain = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453) - 0.5;
    col = clamp(col + grain / 255.0, 0.0, 1.0);

    o_color = vec4(col, 1.0);
}
"#;

unsafe fn compile_fluid_program(gl: &glow::Context) -> Option<GlFluidProgram> {
    unsafe {
        let program = gl.create_program().ok()?;
        let vs = gl.create_shader(glow::VERTEX_SHADER).ok()?;
        gl.shader_source(vs, VERT_SRC_150);
        gl.compile_shader(vs);
        if !gl.get_shader_compile_status(vs) {
            log::warn!(
                "fluid vertex shader compile failed: {}",
                gl.get_shader_info_log(vs)
            );
            gl.delete_shader(vs);
            gl.delete_program(program);
            return None;
        }

        let fs = gl.create_shader(glow::FRAGMENT_SHADER).ok()?;
        gl.shader_source(fs, FRAG_SRC_150);
        gl.compile_shader(fs);
        if !gl.get_shader_compile_status(fs) {
            log::warn!(
                "fluid fragment shader compile failed: {}",
                gl.get_shader_info_log(fs)
            );
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            gl.delete_program(program);
            return None;
        }

        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);
        gl.detach_shader(program, vs);
        gl.detach_shader(program, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);

        if !gl.get_program_link_status(program) {
            log::warn!(
                "fluid shader link failed: {}",
                gl.get_program_info_log(program)
            );
            gl.delete_program(program);
            return None;
        }

        let quad: [f32; 12] = [
            -1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, 1.0,
        ];
        let quad_bytes: &[u8] = std::slice::from_raw_parts(
            quad.as_ptr().cast::<u8>(),
            std::mem::size_of_val(&quad),
        );

        let vao = gl.create_vertex_array().ok();
        if let Some(v) = vao {
            gl.bind_vertex_array(Some(v));
        }
        let vbo = gl.create_buffer().ok()?;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, quad_bytes, glow::STATIC_DRAW);

        if let Some(loc) = gl.get_attrib_location(program, "a_pos") {
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 8, 0);
        }

        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        if vao.is_some() {
            gl.bind_vertex_array(None);
        }

        Some(GlFluidProgram {
            u_time: gl.get_uniform_location(program, "u_time"),
            u_mode: gl.get_uniform_location(program, "u_mode"),
            u_warp: gl.get_uniform_location(program, "u_warp"),
            u_brightness: gl.get_uniform_location(program, "u_brightness"),
            u_frost: gl.get_uniform_location(program, "u_frost"),
            u_c0: gl.get_uniform_location(program, "u_c0"),
            u_c1: gl.get_uniform_location(program, "u_c1"),
            u_c2: gl.get_uniform_location(program, "u_c2"),
            u_c3: gl.get_uniform_location(program, "u_c3"),
            program,
            vao,
            vbo,
        })
    }
}

/// Paints the fluid album-art / Liquid Glass GPU shader across `rect`.
/// Also lays down a fast zero-cost fallback `egui::Mesh` gradient underneath so
/// headless software tests (where `egui_glow` callbacks are not invoked) still
/// render rich, accurate multi-color backgrounds!
pub fn paint_fluid_backdrop(painter: &Painter, rect: Rect, params: FluidShaderParams) {
    // 1. Software / headless fallback mesh (overdrawn cleanly by the GPU shader when GL is active).
    paint_fallback_gradient_mesh(painter, rect, params);

    // 2. GPU fragment shader callback (runs on OpenGL thread via `eframe::egui_glow`).
    let cb = eframe::egui_glow::CallbackFn::new(move |_info, glow_painter| {
        let gl = glow_painter.gl();
        let Ok(mut guard) = gl_cache().lock() else {
            return;
        };
        if !guard.initialized {
            guard.initialized = true;
            guard.program = unsafe { compile_fluid_program(gl) };
        }
        let Some(prog) = guard.program.as_ref() else {
            return;
        };
        unsafe {
            gl.use_program(Some(prog.program));
            if let Some(loc) = prog.u_time.as_ref() {
                gl.uniform_1_f32(Some(loc), params.time_sec);
            }
            if let Some(loc) = prog.u_mode.as_ref() {
                gl.uniform_1_f32(Some(loc), params.mode);
            }
            if let Some(loc) = prog.u_warp.as_ref() {
                gl.uniform_1_f32(Some(loc), params.warp);
            }
            if let Some(loc) = prog.u_brightness.as_ref() {
                gl.uniform_1_f32(Some(loc), params.brightness);
            }
            if let Some(loc) = prog.u_frost.as_ref() {
                gl.uniform_1_f32(Some(loc), params.frost);
            }
            for (loc, c) in [
                (&prog.u_c0, params.colors[0]),
                (&prog.u_c1, params.colors[1]),
                (&prog.u_c2, params.colors[2]),
                (&prog.u_c3, params.colors[3]),
            ] {
                if let Some(u) = loc.as_ref() {
                    gl.uniform_3_f32(Some(u), c[0], c[1], c[2]);
                }
            }

            if let Some(vao) = prog.vao {
                gl.bind_vertex_array(Some(vao));
            } else {
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(prog.vbo));
                if let Some(loc) = gl.get_attrib_location(prog.program, "a_pos") {
                    gl.enable_vertex_attrib_array(loc);
                    gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 8, 0);
                }
            }
            gl.draw_arrays(glow::TRIANGLES, 0, 6);
            if prog.vao.is_some() {
                gl.bind_vertex_array(None);
            }
            gl.use_program(None);
        }
    });

    painter.add(egui::PaintCallback {
        rect,
        callback: Arc::new(cb),
    });
}

fn rgb_f32_to_color(c: [f32; 3], brightness: f32) -> Color32 {
    Color32::from_rgb(
        (c[0] * brightness * 255.0).clamp(0.0, 255.0) as u8,
        (c[1] * brightness * 255.0).clamp(0.0, 255.0) as u8,
        (c[2] * brightness * 255.0).clamp(0.0, 255.0) as u8,
    )
}

fn paint_fallback_gradient_mesh(painter: &Painter, rect: Rect, params: FluidShaderParams) {
    let mut mesh = epaint::Mesh::default();
    let tl = rgb_f32_to_color(params.colors[0], params.brightness);
    let tr = rgb_f32_to_color(params.colors[1], params.brightness);
    let br = rgb_f32_to_color(params.colors[2], params.brightness);
    let bl = rgb_f32_to_color(params.colors[3], params.brightness);
    let center_rgb = [
        (params.colors[0][0] + params.colors[1][0] + params.colors[2][0] + params.colors[3][0]) * 0.25,
        (params.colors[0][1] + params.colors[1][1] + params.colors[2][1] + params.colors[3][1]) * 0.25,
        (params.colors[0][2] + params.colors[1][2] + params.colors[2][2] + params.colors[3][2]) * 0.25,
    ];
    let c = rgb_f32_to_color(center_rgb, params.brightness * 1.05);

    let uv = egui::pos2(0.0, 0.0);
    mesh.vertices.push(epaint::Vertex { pos: rect.left_top(), uv, color: tl });
    mesh.vertices.push(epaint::Vertex { pos: rect.right_top(), uv, color: tr });
    mesh.vertices.push(epaint::Vertex { pos: rect.right_bottom(), uv, color: br });
    mesh.vertices.push(epaint::Vertex { pos: rect.left_bottom(), uv, color: bl });
    mesh.vertices.push(epaint::Vertex { pos: rect.center(), uv, color: c });

    mesh.add_triangle(0, 1, 4);
    mesh.add_triangle(1, 2, 4);
    mesh.add_triangle(2, 3, 4);
    mesh.add_triangle(3, 0, 4);
    painter.add(Shape::mesh(mesh));
}

// ---------------------------------------------------------------------------
// Liquid Glass Surface Chrome (Translucent Fill + Specular Rim + Soft Shadow)
// ---------------------------------------------------------------------------

/// Paints a translucent Liquid Glass surface with optional Fresnel-style specular
/// top-edge highlight, inner refractive glossy sheen, chromatic rim, and soft ambient shadow.
pub fn paint_glass_surface(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    dark: bool,
    transparency: f32,
    refraction_highlights: bool,
    tint_accent: Option<Color32>,
) {
    paint_glass_surface_ex(
        painter,
        rect,
        radius,
        dark,
        false,
        transparency,
        refraction_highlights,
        tint_accent,
    );
}

/// Extended Liquid Glass chrome supporting OLED true-black surfaces with soft drop shadow
/// (for floating cards and popups).
#[allow(clippy::too_many_arguments)]
pub fn paint_glass_surface_ex(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    dark: bool,
    oled: bool,
    transparency: f32,
    refraction_highlights: bool,
    tint_accent: Option<Color32>,
) {
    paint_glass_surface_inner(
        painter,
        rect,
        radius,
        dark,
        oled,
        transparency,
        refraction_highlights,
        tint_accent,
        true,
    );
}

/// Shadow-free Liquid Glass chrome for docked grid panels (`sidebar`, `central`,
/// `lyrics`, `queue`, `friends`, `player_bar`) so adjacent cards keep uniform brightness
/// with zero dark drop-shadow smudging along outer edges or 8px gutters.
#[allow(clippy::too_many_arguments)]
pub fn paint_docked_glass_surface_ex(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    dark: bool,
    oled: bool,
    transparency: f32,
    refraction_highlights: bool,
    tint_accent: Option<Color32>,
) {
    paint_glass_surface_inner(
        painter,
        rect,
        radius,
        dark,
        oled,
        transparency,
        refraction_highlights,
        tint_accent,
        false,
    );
}

/// Shadow-free frosted glass pill chrome for the fullscreen Liquid Karaoke
/// playback capsule: opaque enough that scrolling lyrics never ghost through it,
/// tinted gently with the album accent, and completely free of heavy dark drop shadows.
pub fn paint_floating_capsule_surface(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    tint_accent: Option<Color32>,
) {
    let cr = CornerRadius::same(radius.round().clamp(0.0, 32.0) as u8);
    painter.rect_filled(rect, cr, Color32::from_rgba_unmultiplied(18, 22, 31, 198));
    if let Some(accent) = tint_accent {
        painter.rect_filled(
            rect,
            cr,
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 18),
        );
    }
    painter.rect_stroke(
        rect,
        cr,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 38)),
        StrokeKind::Inside,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_glass_surface_inner(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    dark: bool,
    oled: bool,
    transparency: f32,
    refraction_highlights: bool,
    tint_accent: Option<Color32>,
    draw_shadow: bool,
) {
    let cr = CornerRadius::same(radius.round().clamp(0.0, 32.0) as u8);
    let fill_alpha = (transparency.clamp(0.25, 0.95) * 255.0).round() as u8;

    // 1. Optional ambient drop shadow (floating overlays only; omitted on docked mosaic panels)
    if draw_shadow {
        painter.add(
            epaint::Shadow {
                offset: [0, 8],
                blur: 28,
                spread: 0,
                color: if oled {
                    Color32::from_black_alpha(150)
                } else if dark {
                    Color32::from_black_alpha(115)
                } else {
                    Color32::from_black_alpha(40)
                },
            }
            .as_shape(rect, cr),
        );
    }

    // 2. Frosted translucent base fill
    let base = if oled {
        Color32::from_rgba_unmultiplied(4, 6, 10, fill_alpha.max(185))
    } else if dark {
        Color32::from_rgba_unmultiplied(16, 20, 29, fill_alpha)
    } else {
        Color32::from_rgba_unmultiplied(249, 251, 255, fill_alpha)
    };
    painter.rect_filled(rect, cr, base);

    // 3. Subtle chromatic album-art glass tint veil
    if let Some(accent) = tint_accent {
        let tint_alpha = if oled { 14 } else if dark { 20 } else { 15 };
        painter.rect_filled(
            rect,
            cr,
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), tint_alpha),
        );
    }

    if refraction_highlights {
        // 4. Crisp subtle glass edge stroke
        if !dark {
            painter.rect_stroke(
                rect,
                cr,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(15, 23, 42, 34)),
                StrokeKind::Outside,
            );
        }
        let border = if oled {
            Color32::from_rgba_unmultiplied(255, 255, 255, 36)
        } else if dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, 44)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 225)
        };
        painter.rect_stroke(rect, cr, Stroke::new(1.0, border), StrokeKind::Inside);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn karaoke_detects_neutral_art_before_tinting() {
        let mut album = AlbumColorAnimator::default();
        album.set_target_palette(
            "grey",
            Some(&[[8, 9, 9], [230, 228, 224]]),
            Color32::GREEN,
            true,
        );
        assert!(album.monochrome());
        album.set_target_palette("blue", Some(&[[30, 80, 230]]), Color32::GREEN, true);
        assert!(!album.monochrome());
    }

    #[test]
    fn glass_surface_emits_no_mesh_or_line_segment() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(egui::Pos2::new(40.0, 40.0), egui::vec2(420.0, 56.0));
        let mut shapes = Vec::new();
        for (dark, oled, accent) in [
            (true, false, Some(Color32::from_rgb(200, 80, 90))),
            (true, true, Some(Color32::from_rgb(80, 140, 220))),
            (false, false, None),
        ] {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                paint_glass_surface_ex(
                    ui.painter(),
                    rect,
                    24.0,
                    dark,
                    oled,
                    0.68,
                    true,
                    accent,
                );
            });
            output.textures_delta.clear();
            shapes.extend(output.shapes.into_iter().map(|cs| cs.shape));
        }

        assert!(
            !shapes.is_empty(),
            "paint_glass_surface_ex should emit rounded glass shapes"
        );
        for shape in &shapes {
            assert!(
                !matches!(shape, Shape::Mesh(_)),
                "paint_glass_surface_ex must not emit unclipped rectangular Shape::Mesh"
            );
            assert!(
                !matches!(shape, Shape::LineSegment { .. }),
                "paint_glass_surface_ex must not emit straight horizontal Shape::LineSegment"
            );
        }
    }

    #[test]
    fn select_vibrant_album_rgb_prefers_sapphire_blue_over_olive_grey() {
        // Reproduces covers like "School Days (From Persona)":
        // dominant dark greyish-olive background in bucket 0, bright sapphire blue in bucket 1.
        let colors = [
            [0.28, 0.29, 0.23], // dull olive-grey
            [0.09, 0.36, 0.84], // sapphire blue
            [0.22, 0.23, 0.20], // dark grey
            [0.06, 0.07, 0.09],
        ];
        assert_eq!(select_vibrant_album_rgb(&colors), colors[1]);

        // When bucket 0 is already saturated, the gentle tie-breaker keeps bucket 0.
        let already_vibrant = [
            [0.82, 0.18, 0.20], // strong red
            [0.18, 0.22, 0.84], // comparable blue
            [0.12, 0.14, 0.18],
            [0.05, 0.06, 0.08],
        ];
        assert_eq!(
            select_vibrant_album_rgb(&already_vibrant),
            already_vibrant[0]
        );
    }

    #[test]
    fn docked_panel_and_floating_capsule_emit_no_drop_shadow_or_blur() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(egui::Pos2::new(16.0, 16.0), egui::vec2(460.0, 44.0));
        let accent = Some(Color32::from_rgb(90, 160, 220));

        let mut docked_out = ctx.run_ui(egui::RawInput::default(), |ui| {
            paint_docked_glass_surface_ex(ui.painter(), rect, 14.0, true, false, 0.72, true, accent);
        });
        docked_out.textures_delta.clear();
        let docked_rects: Vec<_> = docked_out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                Shape::Rect(r) => Some(r),
                _ => None,
            })
            .collect();
        assert!(!docked_rects.is_empty());
        assert!(
            docked_rects.iter().all(|r| r.blur_width == 0.0),
            "docked panels must not emit blurred drop shadows that darken edges/gutters"
        );

        let mut capsule_out = ctx.run_ui(egui::RawInput::default(), |ui| {
            paint_floating_capsule_surface(ui.painter(), rect, 22.0, accent);
        });
        capsule_out.textures_delta.clear();
        let capsule_rects: Vec<_> = capsule_out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                Shape::Rect(r) => Some(r),
                _ => None,
            })
            .collect();
        assert!(!capsule_rects.is_empty());
        assert!(
            capsule_rects.iter().all(|r| r.blur_width == 0.0),
            "floating karaoke capsule must not emit heavy blurred drop shadow"
        );
        assert!(
            capsule_rects[0].fill.a() >= 180 && capsule_rects[0].fill.a() <= 220,
            "floating karaoke capsule base fill must prevent lyrics bleed-through, got alpha {}",
            capsule_rects[0].fill.a()
        );
    }
}
