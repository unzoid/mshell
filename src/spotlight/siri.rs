//! 480 Hz GPU Liquid Glass + New Siri Effect rendering & spring state machine.
//!
//! All animated visuals (dark obsidian Search Pill <-> compact `Working` Pill <->
//! Siri Chat Window morphs, 6-dot luminous comet spinner, glowing cool-white/ice-blue
//! caret bloom, and morphing Liquid Glass panels) are driven purely via `uiui_render`
//! layer frames/opacities/shadows/gradients and `GlassGroup` in-place SDF updates:
//! zero per-frame heap allocations, zero per-frame GPU texture uploads, and zero
//! CPU readbacks.

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::time::Instant;
use uiui::{
    animation::{Animated, Spring},
    glass::{Appearance, GlassGroup, GlassMaterial, GlassShape, GlassVariant},
};
use uiui_render::{
    color::{Color, ColorMatrix, rgba},
    filter::Filter,
    geometry::{CornerRadii, Rect, point as upoint, rect, size as usize_},
    layer::{
        Contents, CornerCurve, Highlight, Layer, SdfEffect, SdfElementLayer, SdfLayer, Shadow,
        ShadowPlacement,
    },
};

// Exact measured macOS Tahoe Spotlight & New Siri geometry (logical points).
pub const PILL_W: f64 = 520.0;
pub const PILL_H: f64 = 68.0;
pub const PILL_R: f64 = 34.0;
pub const PANEL_GAP: f64 = 11.0;

pub const DEFAULT_PANEL_W: f64 = 520.0;
pub const DEFAULT_PANEL_H: f64 = 213.0;
pub const DEFAULT_PANEL_R: f64 = 36.5;

pub const LIST_PANEL_W: f64 = 520.0;
pub const LIST_PANEL_H: f64 = 490.0;
pub const LIST_PANEL_R: f64 = 37.0;

pub const FILES_PANEL_W: f64 = 840.0;
pub const FILES_PANEL_H: f64 = 520.0;
pub const FILES_PANEL_R: f64 = 37.0;

pub const RESULTS_PANEL_W: f64 = 520.0;
pub const RESULTS_PANEL_H: f64 = 410.0;
pub const RESULTS_PANEL_R: f64 = 37.0;

pub const SHOW_RESULTS_W: f64 = 148.0;
pub const SHOW_RESULTS_H: f64 = 43.0;
pub const SHOW_RESULTS_R: f64 = 21.5;

pub const WORKING_W: f64 = 148.0;
pub const LOOKING_W: f64 = 196.0;
pub const LOOKING_AT: f32 = 1.06;
pub const GATHER_AT: f32 = 0.075;

pub fn loading_width(age: f32, reduced: bool) -> f64 {
    if !reduced && age < GATHER_AT {
        PILL_W
    } else if age < LOOKING_AT {
        WORKING_W
    } else {
        LOOKING_W
    }
}

// Sampled from the follow-up at 9.8s. The message first gathers in the field,
// then travels most of the distance in the next 200ms.
pub fn send_progress(age: f32) -> f32 {
    const SAMPLES: [f32; 7] = [0., 0.016, 0.196, 0.605, 0.884, 0.979, 1.];
    let frame = (age * 10.).clamp(0., 6.);
    let i = (frame as usize).min(5);
    let u = frame - i as f32;
    let a = SAMPLES[i];
    let b = SAMPLES[i + 1];
    // Harmonic mean slopes keep even the slow lead-in monotone.
    let slope = |i: usize| {
        if i == 0 || i == 6 {
            return 0.;
        }
        let left = SAMPLES[i] - SAMPLES[i - 1];
        let right = SAMPLES[i + 1] - SAMPLES[i];
        2. * left * right / (left + right)
    };
    let (m, n) = (slope(i), slope(i + 1));
    (a + u * (m + u * (3. * (b - a) - 2. * m - n + u * (m + n - 2. * (b - a))))).clamp(a, b)
}

pub fn reply_delay(row: usize) -> f32 {
    row.min(14) as f32 * 0.032
}

pub fn reply_progress(age: f32, delay: f32) -> f32 {
    let t = ((age - delay) / 0.25).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub const WORKING_H: f64 = 53.0;
pub const WORKING_R: f64 = 26.5;

pub const CHAT_W: f64 = 420.0;
pub const CHAT_H: f64 = 600.0;
pub const CHAT_EXPANDED_W: f64 = 520.0;
pub const CHAT_EXPANDED_H: f64 = 640.0;
pub const CHAT_R: f64 = 35.0;

/// Fast cubic-bezier(0.22, 1, 0.36, 1) ease-out approximation for 125 ms Spotlight open.
pub fn ease_out_quintic(t: f64) -> f64 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u * u
}

/// Dark obsidian Liquid Glass material used by the Search Pill, Working Pill, and Siri Chat Window.
pub fn dark_obsidian_material(size: (f64, f64), scale: f64) -> GlassMaterial {
    let base = GlassMaterial::resolve(
        GlassVariant::Regular,
        usize_(size.0.max(24.0), size.1.max(24.0)),
        Appearance::Dark,
        scale.max(2.0),
    );
    crate::clarity::tuned(GlassMaterial {
        blur_radius: 12.0,
        fill_blur_radius: 16.0,
        fill_darken_opacity: 0.27,
        fill_lighten_opacity: 0.0,
        fill_normal_opacity: 0.16,
        face_white: 1.04,
        face_black: 0.05,
        face_saturation: 1.12,
        face_max_luminance: 0.54,
        inner_refraction_amount: -(size.1.min(size.0) * 0.42).min(42.0),
        inner_refraction_height: (size.1.min(size.0) * 0.22).min(18.0),
        outer_refraction_amount: 16.0,
        outer_refraction_height: 14.0,
        outer_refraction_opacity: 0.55,
        shadow_opacity: 0.46,
        shadow_radius: 26.0,
        shadow_offset: 12.0,
        shadow_color: rgba(0.0, 0.0, 0.0, 0.84),
        light_amount: 0.13,
        light_spread: 5.0 * PI / 12.0,
        ..base
    })
}

/// Lighter frosted Liquid Glass material used by Default, Applications, Files, Actions,
/// Clipboard, Search Results, and the `Show Results` floating pill.
pub fn light_panel_material(size: (f64, f64), scale: f64) -> GlassMaterial {
    let base = GlassMaterial::resolve(
        GlassVariant::Regular,
        usize_(size.0.max(24.0), size.1.max(24.0)),
        Appearance::Dark,
        scale.max(2.0),
    );
    crate::clarity::tuned(GlassMaterial {
        blur_radius: 18.0,
        fill_blur_radius: 21.0,
        fill_darken_opacity: 0.32,
        fill_lighten_opacity: 0.08,
        fill_normal_opacity: 0.18,
        face_white: 1.06,
        face_black: 0.055,
        face_saturation: 1.10,
        face_max_luminance: 0.52,
        inner_refraction_amount: -(size.1.min(size.0) * 0.34).min(46.0),
        inner_refraction_height: (size.1.min(size.0) * 0.20).min(18.0),
        outer_refraction_amount: 18.0,
        outer_refraction_height: 16.0,
        outer_refraction_opacity: 0.60,
        shadow_opacity: 0.91,
        shadow_radius: 27.0,
        shadow_offset: 18.0,
        shadow_color: rgba(0.0, 0.0, 0.0, 0.82),
        light_amount: 0.18,
        light_spread: FRAC_PI_2,
        ..base
    })
}

#[rustfmt::skip]
fn rim_vibrancy_matrix(bias: f32) -> ColorMatrix {
    ColorMatrix([
        1.0, 0.0, 0.0, 0.0, bias,
        0.0, 1.0, 0.0, 0.0, bias,
        0.0, 0.0, 1.0, 0.0, bias,
        0.0, 0.0, 0.0, 1.0, 0.0,
    ])
}

/// Crisp 1pt specular rim overlay using `uiui_render`'s fused single-pass SDF highlight.
pub struct SpecularRim {
    field: SdfLayer,
    element: SdfElementLayer,
}

impl SpecularRim {
    pub fn new(bias: f32) -> Self {
        let field = SdfLayer::new();
        field.set_anchor_point(upoint(0.0, 0.0));
        field.set_frame(rect(0.0, 0.0, 0.0, 0.0));
        field.set_filters(vec![Filter::VibrantColorMatrix {
            matrix: rim_vibrancy_matrix(bias),
            clamp_limit: 1.0,
            preserves_hue: false,
        }]);
        let element = SdfElementLayer::new();
        field.add_sublayer(&element);
        field.set_hidden(true);
        Self { field, element }
    }

    pub fn layer(&self) -> &Layer {
        &self.field
    }

    pub fn set_shape(&self, shape: Rect, radius: f64, amount: f64, angle: f64) {
        if shape.is_empty() || amount <= 0.001 {
            self.field.set_hidden(true);
            return;
        }
        self.field.set_hidden(false);
        self.field
            .set_effect(SdfEffect::KeyFillHighlight(Highlight {
                color: Color::WHITE,
                height: 1.0,
                angle,
                spread: 86.0 * PI / 180.0,
                amount,
                curvature: 0.78,
                diffuse_height_scale: 1.0,
                diffuse_amount_scale: 0.04,
                diffuse_spread_scale: 0.75,
            }));
        let clamped = radius.clamp(0.0, shape.size.shorter_side() * 0.5);
        self.element.set_frame(shape);
        self.element.set_corner_radii(CornerRadii::all(clamped));
        self.element.set_corner_curve(CornerCurve::Continuous);
        self.element.set_ovalization(0.25);
    }

    pub fn hide(&self) {
        self.field.set_hidden(true);
    }
}

/// Reusable 6-dot clockwise luminous comet ring spinner (used for both the `Working` pill
/// at `ring_r = 12 pt` and the inline Siri Chat thinking indicator at `ring_r = 6.5 pt`).
/// Zero per-frame heap allocations: updates only `frame`, `corner_radii`, `background`,
/// `shadow`, and `opacity` on 6 pre-allocated `Layer`s!
pub struct CometSpinner {
    pub root: Layer,
    dots: [Layer; 6],
}

impl CometSpinner {
    pub fn new() -> Self {
        let root = Layer::new();
        let dots = std::array::from_fn(|_| {
            let dot = Layer::new();
            dot.set_corner_curve(CornerCurve::Circular);
            dot.set_background(Color::WHITE);
            dot.set_hidden(true);
            root.add_sublayer(&dot);
            dot
        });
        root.set_hidden(true);
        Self { root, dots }
    }

    /// Update the 6-dot comet spinner.
    /// - `center`: `(cx, cy)` in root coordinates (logical points).
    /// - `ring_r`: target orbit radius (`12.0` for Working pill, `6.5` for mini chat spinner).
    /// - `elapsed_s`: seconds since spinner spawned (drives radial split + 1.0 s/rev clockwise spin).
    /// - `split_start_s` / `split_dur_s`: time window over which the single white dot radially blooms into 6 dots.
    /// - `opacity`: overall spinner visibility `[0, 1]`.
    pub fn update(
        &self,
        center: (f64, f64),
        ring_r: f64,
        elapsed_s: f64,
        split_start_s: f64,
        split_dur_s: f64,
        opacity: f64,
    ) {
        if opacity <= 0.002 {
            self.root.set_hidden(true);
            return;
        }
        self.root.set_hidden(false);
        self.root.set_opacity(opacity.clamp(0.0, 1.0));

        let scale = (ring_r / 12.0).clamp(0.45, 1.25);
        let split_t = if split_dur_s <= 1e-4 {
            1.0
        } else {
            ease_out_quintic(((elapsed_s - split_start_s) / split_dur_s).clamp(0.0, 1.0))
        };

        // Before the split starts, show only dot 0 as the gliding single white dot.
        if split_t <= 0.01 {
            let d = 8.6 * scale;
            let dot = &self.dots[0];
            dot.set_hidden(false);
            dot.set_frame(rect(center.0 - d * 0.5, center.1 - d * 0.5, d, d));
            dot.set_corner_radius(d * 0.5);
            dot.set_background(Color::WHITE);
            dot.set_opacity(1.0);
            dot.set_shadow(Shadow {
                color: rgba(0.75, 0.84, 1.0, 1.0),
                opacity: 0.90,
                radius: 5.5 * scale,
                offset: upoint(0.0, 0.0),
                placement: ShadowPlacement::Below,
            });
            for other in &self.dots[1..] {
                other.set_hidden(true);
            }
            return;
        }

        // Exact 1.0 s/rev clockwise rotation (screen Y points down -> +theta is clockwise).
        let spin_angle = (elapsed_s - split_start_s).max(0.0) * TAU;
        let current_r = ring_r * split_t;

        for (i, dot) in self.dots.iter().enumerate() {
            // Evenly spaced 60° apart; index 0 is comet head, indices 1..5 trail counter-clockwise behind it.
            let trail_idx = i as f64;
            let theta = spin_angle - trail_idx * (TAU / 6.0) - FRAC_PI_2;
            let cx = center.0 + current_r * theta.cos();
            let cy = center.1 + current_r * theta.sin();

            // Smooth comet profile around the 6 dots:
            // Head (i=0): ~8.9 pt core + wide cool-white/ice-blue bloom (~16 pt total halo).
            // The trailing dots taper faster on the leading side.
            // Tail (i=2, 3, 4): crisp small 2.8–4.3 pt white cores + tight halo.
            let weight = [1.0, 0.63, 0.35, 0.12, 0.0, 0.18][i];

            let core_d = (2.8 + (8.9 - 2.8) * weight) * scale;
            let halo_sigma = (2.4 + (7.2 - 2.4) * weight) * scale;
            let halo_opacity = 0.42 + 0.52 * weight;

            // Halo tint transitions smoothly from bright ice-white `#e0e7ff` at head to cool indigo `#6c78b8` on tail.
            let halo_color = rgba(
                (0.42 + 0.46 * weight) as f32,
                (0.47 + 0.44 * weight) as f32,
                (0.74 + 0.26 * weight) as f32,
                1.0,
            );

            dot.set_hidden(false);
            dot.set_frame(rect(cx - core_d * 0.5, cy - core_d * 0.5, core_d, core_d));
            dot.set_corner_radius(core_d * 0.5);
            dot.set_background(rgba(1.0, 1.0, 1.0, (0.72 + 0.28 * weight) as f32));
            dot.set_opacity(if i == 0 { 1.0 } else { split_t });
            dot.set_shadow(Shadow {
                color: halo_color,
                opacity: halo_opacity,
                radius: halo_sigma,
                offset: upoint(0.0, 0.0),
                placement: ShadowPlacement::Below,
            });
        }
    }

    pub fn hide(&self) {
        self.root.set_hidden(true);
    }
}

/// Exact uniform sinusoidal `"Working"` text breathing luminance (period = 2.50 s, 0.4 Hz).
/// Peaks at `#e1e5eb` (~88% white), dips smoothly to `#4a4a52` (~29% white).
pub fn working_text_alpha(elapsed_s: f64) -> f32 {
    let wave = 0.5 + 0.5 * (elapsed_s * TAU / 2.50).cos();
    (0.30 + 0.60 * wave) as f32
}

/// Glowing cool-white / ice-blue Spotlight caret layers (core + inner bloom + outer bloom).
pub struct GlowingCaret {
    pub root: Layer,
    outer_bloom: Layer,
    inner_bloom: Layer,
    core: Layer,
}

impl GlowingCaret {
    pub fn new() -> Self {
        let root = Layer::new();

        let outer_bloom = Layer::new();
        outer_bloom.set_corner_curve(CornerCurve::Continuous);
        outer_bloom.set_background(rgba(0.49, 0.51, 0.55, 0.36));
        outer_bloom.set_shadow(Shadow {
            color: rgba(0.74, 0.79, 0.88, 1.0),
            opacity: 0.85,
            radius: 7.5,
            offset: upoint(0.0, 0.0),
            placement: ShadowPlacement::Below,
        });
        root.add_sublayer(&outer_bloom);

        let inner_bloom = Layer::new();
        inner_bloom.set_corner_curve(CornerCurve::Continuous);
        inner_bloom.set_background(rgba(0.87, 0.90, 0.97, 0.65));
        inner_bloom.set_shadow(Shadow {
            color: rgba(0.83, 0.89, 0.98, 1.0),
            opacity: 0.92,
            radius: 2.6,
            offset: upoint(0.0, 0.0),
            placement: ShadowPlacement::Below,
        });
        root.add_sublayer(&inner_bloom);

        let core = Layer::new();
        core.set_corner_curve(CornerCurve::Continuous);
        core.set_background(Color::WHITE);
        root.add_sublayer(&core);

        root.set_hidden(true);
        Self {
            root,
            outer_bloom,
            inner_bloom,
            core,
        }
    }

    /// Place the glowing caret centered vertically at `(x, center_y)` with height `h`
    /// (`29.5` pt in the Search Pill, `17.0` pt in the Siri Chat composer).
    pub fn update(&self, x: f64, center_y: f64, height: f64, pulse_s: f64, visible_opacity: f64) {
        if visible_opacity <= 0.002 {
            self.root.set_hidden(true);
            return;
        }
        // Smooth luminous breath (stays crisp while typing; gently pulses when idle).
        let breath = if pulse_s < 0.45 {
            1.0
        } else {
            let phase = (pulse_s - 0.45) * TAU / 1.12;
            (0.5 + 0.88 * phase.cos()).clamp(0.0, 1.0)
        };
        let alpha = (visible_opacity * breath).clamp(0.0, 1.0);
        self.root.set_hidden(false);
        self.root.set_opacity(alpha);

        let core_w = if height >= 24.0 { 2.0 } else { 1.5 };
        let x = x - core_w * 0.5;
        let top = center_y - height * 0.5;
        self.outer_bloom
            .set_frame(rect(x - 1.5, top - 1.5, core_w + 3.0, height + 3.0));
        self.outer_bloom.set_corner_radius((core_w + 3.0) * 0.5);

        self.inner_bloom
            .set_frame(rect(x - 0.6, top - 0.5, core_w + 1.2, height + 1.0));
        self.inner_bloom.set_corner_radius((core_w + 1.2) * 0.5);

        self.core.set_frame(rect(x, top, core_w, height));
        self.core.set_corner_radius(core_w * 0.5);
    }

    pub fn hide(&self) {
        self.root.set_hidden(true);
    }
}

/// High-level visual phase of the New Siri flow inside Spotlight.
#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub is_user: bool,
    pub text: String,
    pub sent_at: Instant,
    pub failed: bool,
}

#[derive(Clone, Debug)]
pub enum SiriPhase {
    /// Normal Spotlight pill + optional panel below.
    Inactive,
    /// Phase 1 & 2: Morphing into compact `148×53` `Working` pill + 6-dot comet spinner.
    Working { started: Instant, prompt: String },
    /// Phase 3: `420×600` (or expanded `520×640`) dark-top Siri Chat Window.
    Chat {
        entered: Instant,
        messages: Vec<ChatMessage>,
        /// Optional in-flight follow-up thinking spinner before revealing reply.
        thinking: Option<Instant>,
        expanded: bool,
    },
}

/// Complete 480 Hz spring-animated layout state for Spotlight + New Siri.
pub struct SpotlightMotion {
    pub open_progress: f64,
    pub opening_since: Option<Instant>,
    pub closing_since: Option<Instant>,

    // Primary container (Search Pill <-> Working Pill <-> Siri Chat Window)
    pub primary_w: Animated,
    pub primary_h: Animated,
    pub primary_r: Animated,
    primary_spring: Spring,

    // Secondary panel below the Search Pill (Default / List / Files / Results / Show Results)
    pub panel_w: Animated,
    pub panel_h: Animated,
    pub panel_r: Animated,
    pub panel_opacity: Animated,

    // Smoothly gliding caret X & selection pill Y
    pub caret_x: Animated,
    pub caret_last_edit: Instant,
    pub selection_y: Animated,
    pub selection_alpha: Animated,
    pub reduced: bool,

    pub last_tick: Option<Instant>,
}

impl SpotlightMotion {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            open_progress: 0.0,
            opening_since: None,
            closing_since: None,
            primary_w: Animated::at(PILL_W),
            primary_h: Animated::at(PILL_H),
            primary_r: Animated::at(PILL_R),
            primary_spring: Spring::from_response(0.30, 0.80),
            panel_w: Animated::at(DEFAULT_PANEL_W),
            panel_h: Animated::at(DEFAULT_PANEL_H),
            panel_r: Animated::at(DEFAULT_PANEL_R),
            panel_opacity: Animated::at(1.0),
            caret_x: Animated::at(38.5),
            caret_last_edit: now,
            selection_y: Animated::at(0.0),
            selection_alpha: Animated::at(0.),
            reduced: false,
            last_tick: None,
        }
    }

    pub fn snap_for_open(&mut self, panel_target: Option<(f64, f64, f64)>, caret_x: f64) {
        let now = Instant::now();
        self.reduced = !crate::motion::enabled();
        self.selection_alpha.set(0.);
        self.open_progress = 0.0;
        self.opening_since = Some(now);
        self.closing_since = None;
        self.primary_w.set(PILL_W);
        self.primary_h.set(PILL_H);
        self.primary_r.set(PILL_R);
        self.primary_spring = Spring::from_response(0.30, 0.80);

        if let Some((w, h, r)) = panel_target {
            self.panel_w.set(w);
            self.panel_h.set(h);
            self.panel_r.set(r);
            self.panel_opacity.set(1.0);
        } else {
            self.panel_w.set(PILL_W);
            self.panel_h.set(0.0);
            self.panel_r.set(DEFAULT_PANEL_R);
            self.panel_opacity.set(0.0);
        }
        self.caret_x.set(caret_x);
        self.caret_last_edit = now;
        self.last_tick = Some(now);
    }

    pub fn set_primary_target(&mut self, w: f64, h: f64, r: f64, response: f64, damping: f64) {
        self.primary_spring = Spring::from_response(response, damping);
        self.primary_w.target = w;
        self.primary_h.target = h;
        self.primary_r.target = r;
        if self.last_tick.is_none() {
            self.last_tick = Some(Instant::now());
        }
    }

    pub fn set_panel_target(&mut self, target: Option<(f64, f64, f64)>) {
        match target {
            Some((w, h, r)) => {
                if self.panel_opacity.value < 0.05 {
                    // Materialize smoothly from just inside the final edges when opening from collapsed.
                    self.panel_w.set(w * 0.91);
                    self.panel_h.set((h * 0.30).max(28.0));
                    self.panel_r.set(r);
                }
                self.panel_w.target = w;
                self.panel_h.target = h;
                self.panel_r.target = r;
                self.panel_opacity.target = 1.0;
            }
            None => {
                self.panel_w.target = self.panel_w.value * 0.94;
                self.panel_h.target = 0.0;
                self.panel_opacity.target = 0.0;
            }
        }
        if self.last_tick.is_none() {
            self.last_tick = Some(Instant::now());
        }
    }

    pub fn set_caret_target(&mut self, x: f64, snap: bool) {
        if snap {
            self.caret_x.set(x);
        } else {
            self.caret_x.target = x;
        }
        self.caret_last_edit = Instant::now();
    }

    pub fn highlight(&mut self, row: Option<usize>) {
        if let Some(i) = row {
            if self.selection_alpha.value < 0.01 {
                self.selection_y.set(i as f64);
            }
            self.selection_y.target = i as f64;
        }
        self.selection_alpha.target = if row.is_some() { 1. } else { 0. };
    }

    /// Advance all springs to `now`. Returns `(still_animating, close_finished)`.
    pub fn advance(&mut self, siri: &SiriPhase) -> (bool, bool) {
        let now = Instant::now();
        let dt = self
            .last_tick
            .replace(now)
            .map_or(0.0, |prev| (now - prev).as_secs_f64().min(0.05));

        let mut close_finished = false;

        if let Some(start) = self.opening_since {
            let t = (now - start).as_secs_f64() / 0.125;
            if t >= 1.0 {
                self.open_progress = 1.0;
                self.opening_since = None;
            } else {
                self.open_progress = ease_out_quintic(t);
            }
        }

        if let Some(start) = self.closing_since {
            let t = (now - start).as_secs_f64() / 0.175;
            if t >= 1.0 {
                self.open_progress = 0.0;
                self.closing_since = None;
                close_finished = true;
            } else {
                self.open_progress = 1.0 - ease_out_quintic(t);
            }
        }

        if self.reduced {
            for a in [
                &mut self.primary_w,
                &mut self.primary_h,
                &mut self.primary_r,
                &mut self.panel_w,
                &mut self.panel_h,
                &mut self.panel_r,
                &mut self.caret_x,
                &mut self.selection_y,
            ] {
                a.set(a.target);
            }
        }

        // Primary morph spring
        self.primary_w.advance(self.primary_spring, dt);
        self.primary_h.advance(self.primary_spring, dt);
        self.primary_r.advance(self.primary_spring, dt);
        let _ = self.primary_w.settle(0.05, 0.2);
        let _ = self.primary_h.settle(0.05, 0.2);
        let _ = self.primary_r.settle(0.05, 0.2);

        // Panel morph spring (270 ms open, snappy 165 ms close)
        let panel_closing = self.panel_opacity.target < 0.5;
        let panel_spring = if panel_closing {
            Spring::from_response(0.165, 0.96)
        } else {
            Spring::from_response(0.275, 0.86)
        };
        self.panel_w.advance(panel_spring, dt);
        self.panel_h.advance(panel_spring, dt);
        self.panel_r.advance(panel_spring, dt);
        self.panel_opacity.advance(
            Spring::from_response(if panel_closing { 0.11 } else { 0.20 }, 1.0),
            dt,
        );
        let _ = self.panel_w.settle(0.05, 0.2);
        let _ = self.panel_h.settle(0.05, 0.2);
        let _ = self.panel_r.settle(0.05, 0.2);
        let _ = self.panel_opacity.settle(0.002, 0.01);

        // Caret glide spring
        let caret_spring = Spring::from_response(0.11, 1.0);
        self.caret_x.advance(caret_spring, dt);
        let _ = self.caret_x.settle(0.05, 0.2);

        // Selection highlight glide spring
        let sel_spring = Spring::from_response(0.16, 0.92);
        self.selection_y.advance(sel_spring, dt);
        self.selection_alpha
            .advance(Spring::from_response(0.16, 1.0), dt);
        let _ = self.selection_alpha.settle(0.002, 0.01);
        let _ = self.selection_y.settle(0.05, 0.2);

        // Keep spring motion, the comet, and the reply reveal on the display clock.
        // Once settled, the view schedules the caret separately.
        let moving = self.opening_since.is_some()
            || self.closing_since.is_some()
            || [
                self.primary_w,
                self.primary_h,
                self.primary_r,
                self.panel_w,
                self.panel_h,
                self.panel_r,
                self.panel_opacity,
                self.caret_x,
                self.selection_y,
                self.selection_alpha,
            ]
            .iter()
            .any(|a| a.value != a.target || a.velocity != 0.)
            || match siri {
                SiriPhase::Inactive => false,
                SiriPhase::Working { .. } => true,
                SiriPhase::Chat {
                    entered,
                    messages,
                    thinking,
                    ..
                } => {
                    thinking.is_some()
                        || entered.elapsed().as_secs_f32() < 0.60
                        || messages
                            .last()
                            .is_some_and(|msg| msg.sent_at.elapsed().as_secs_f32() < 1.0)
                }
            };
        if !moving {
            self.last_tick = None;
        }
        (moving, close_finished)
    }
}

/// Complete `uiui_render` GPU layer tree for Spotlight's refracted Liquid Glass surfaces,
/// dark obsidian gradients, specular rims, 6-dot comet spinners, and glowing caret.
pub struct SpotlightGpuLayers {
    pub root: Layer,

    // Primary container (Search Pill <-> Working Pill <-> Siri Chat Window)
    primary_glass: GlassGroup,
    primary_clip: Layer,
    obsidian_top: Layer,
    primary_rim: SpecularRim,

    // Secondary Liquid Glass panel below the Search Pill
    panel_root: Layer,
    panel_glass: GlassGroup,
    panel_clip: Layer,
    panel_tint: Layer,
    panel_rim: SpecularRim,

    // Animated Siri comet spinners & glowing caret
    pub working_spinner: CometSpinner,
    pub chat_spinner: CometSpinner,
    pub caret: GlowingCaret,
}

impl SpotlightGpuLayers {
    pub fn new(scale: f64) -> Self {
        let root = Layer::new();

        // 1. Secondary panel sits below the primary pill in Z-order so shadows & morphs layer cleanly.
        let panel_root = Layer::new();
        let panel_glass = GlassGroup::new(scale);
        let panel_clip = Layer::new();
        panel_clip.set_masks_to_bounds(true);
        panel_clip.set_corner_curve(CornerCurve::Continuous);
        let panel_tint = Layer::new();
        panel_clip.add_sublayer(&panel_tint);
        let panel_rim = SpecularRim::new(0.28);
        panel_root.add_sublayer(panel_glass.layer());
        panel_root.add_sublayer(&panel_clip);
        panel_root.add_sublayer(panel_rim.layer());
        root.add_sublayer(&panel_root);

        // 2. Primary dark-obsidian glass container (Search Pill <-> Working Pill <-> Siri Chat Window).
        let primary_glass = GlassGroup::new(scale);
        let primary_clip = Layer::new();
        primary_clip.set_masks_to_bounds(true);
        primary_clip.set_corner_curve(CornerCurve::Continuous);

        let obsidian_top = Layer::new();
        primary_clip.add_sublayer(&obsidian_top);

        let primary_rim = SpecularRim::new(0.24);
        let working_spinner = CometSpinner::new();
        let chat_spinner = CometSpinner::new();
        let caret = GlowingCaret::new();

        root.add_sublayer(primary_glass.layer());
        root.add_sublayer(&primary_clip);
        root.add_sublayer(primary_rim.layer());
        root.add_sublayer(&working_spinner.root);
        root.add_sublayer(&chat_spinner.root);
        root.add_sublayer(&caret.root);

        Self {
            root,
            primary_glass,
            primary_clip,
            obsidian_top,
            primary_rim,
            panel_root,
            panel_glass,
            panel_clip,
            panel_tint,
            panel_rim,
            working_spinner,
            chat_spinner,
            caret,
        }
    }

    pub fn clear(&self) {
        self.primary_glass.set_shapes([]);
        self.primary_rim.hide();
        self.panel_glass.set_shapes([]);
        self.panel_rim.hide();
        self.panel_root.set_hidden(true);
        self.primary_clip.set_hidden(true);
        self.working_spinner.hide();
        self.chat_spinner.hide();
        self.caret.hide();
    }

    /// Synchronize every GPU layer to the current frame's spring geometry & Siri phase.
    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &self,
        canvas_w: f64,
        pill_top: f64,
        panel_y: f64,
        scale: f64,
        motion: &SpotlightMotion,
        siri: &SiriPhase,
        caret_visible: bool,
        caret_pos: (f64, f64, f64),
        chat_spinner_pos: Option<(f64, f64, f64, f64)>,
    ) {
        // The lens fades with its contents, and is never gone while it still moves.
        let comes = motion.opening_since.is_some() || motion.closing_since.is_some();
        let open_op = if comes {
            motion.open_progress.clamp(0.003, 1.)
        } else {
            motion.open_progress.clamp(0.0, 1.0)
        };
        if open_op <= 0.002 {
            self.clear();
            return;
        }
        self.root.set_opacity(open_op);
        let cx = canvas_w * 0.5;

        // ── Primary Dark Obsidian Liquid Glass container ──
        let pw = motion.primary_w.value.max(40.0);
        let ph = motion.primary_h.value.max(32.0);
        let pr = motion.primary_r.value.clamp(0.0, pw.min(ph) * 0.5);
        let px = cx - pw * 0.5;
        let py = pill_top;
        let primary_rect = rect(px, py, pw, ph);

        self.primary_glass.set_display_scale(scale);
        self.primary_glass
            .set_material(dark_obsidian_material((pw, ph), scale));
        self.primary_glass
            .set_shapes([GlassShape::new(primary_rect, pr)]);

        // One continuous scrim, including at non-integer device scales. Blend the
        // lower stop as the capsule expands, avoiding a colour step on the way to chat.
        let chat = ((ph - PILL_H) / (CHAT_H - PILL_H)).clamp(0.0, 1.0) as f32;
        self.primary_clip.set_hidden(false);
        self.primary_clip.set_frame(primary_rect);
        self.primary_clip.set_corner_radius(pr);
        self.obsidian_top.set_frame(rect(0.0, 0.0, pw, ph));
        // The dark scrim comes in as the small clear lens opens.
        let strength = motion.open_progress.clamp(0., 1.) as f32;
        self.obsidian_top.set_contents(Contents::Gradient {
            colors: [
                // Modulate luminance only. Hue comes from the live backdrop behind the lens.
                rgba(0.0, 0.0, 0.0, 0.20 + 0.778 * strength),
                rgba(0.0, 0.0, 0.0, 0.08 + 0.12 * chat),
            ],
            start: upoint(0.5, 0.0),
            end: upoint(0.5, 1.0),
        });

        // Bottom-bright crisp specular rim on primary pill / chat window.
        self.primary_rim.set_shape(primary_rect, pr, 0.29, 0.0);

        // Secondary Liquid Glass panel, 11 pt inward from the search field.
        let pop = motion.panel_opacity.value.clamp(0.0, 1.0);
        let spw = motion.panel_w.value;
        let sph = motion.panel_h.value;
        if pop <= 0.005 || sph <= 4.0 {
            self.panel_root.set_hidden(true);
            self.panel_glass.set_shapes([]);
            self.panel_rim.hide();
        } else {
            self.panel_root.set_hidden(false);
            self.panel_root.set_opacity(pop);
            let spr = motion.panel_r.value.clamp(0.0, spw.min(sph) * 0.5);
            let spx = cx - spw * 0.5;
            let spy = panel_y;
            let panel_rect = rect(spx, spy, spw, sph);

            self.panel_glass.set_display_scale(scale);
            self.panel_glass
                .set_material(light_panel_material((spw, sph), scale));
            self.panel_glass
                .set_shapes([GlassShape::new(panel_rect, spr)]);

            self.panel_clip.set_frame(panel_rect);
            self.panel_clip.set_corner_radius(spr);
            self.panel_tint.set_frame(rect(0.0, 0.0, spw, sph));
            self.panel_tint.set_contents(Contents::Gradient {
                colors: [rgba(0., 0., 0., 0.30), rgba(0., 0., 0., 0.13)],
                start: upoint(0.5, 0.0),
                end: upoint(0.5, 1.0),
            });
            self.panel_rim.set_shape(panel_rect, spr, 0.31, 0.0);
        }

        // ── Working 6-dot Comet Spinner (Phase 1 -> Phase 2 -> Phase 3 dissolve) ──
        match siri {
            SiriPhase::Working { started, .. } => {
                let elapsed = started.elapsed().as_secs_f64();
                let glide = if motion.reduced {
                    1.
                } else {
                    let t = ((elapsed - 0.028) / 0.20).clamp(0., 1.);
                    t * t * (3. - 2. * t)
                };
                let target = px + 28.;
                let start =
                    (cx - PILL_W / 2. + motion.caret_x.value).clamp(px + 12., px + pw - 12.);
                let spin_cx = start + (target - start) * glide;
                let spin_cy =
                    py + ph * 0.5 - (7. + 6. * (glide * std::f64::consts::PI).sin()) * (1. - glide);
                self.working_spinner.update(
                    (spin_cx, spin_cy),
                    12.0,
                    if motion.reduced { 0.42 } else { elapsed },
                    0.174,
                    0.23,
                    1.,
                );
            }
            SiriPhase::Chat {
                entered, messages, ..
            } => {
                // 0..133ms of Phase 3: dissolve the Working spinner near the top of the expanding card.
                let t = entered.elapsed().as_secs_f64() / 0.133;
                if t < 1.0 && !motion.reduced && !messages.is_empty() {
                    let fade = (1.0 - t).clamp(0.0, 1.0);
                    let since = entered.duration_since(messages[0].sent_at).as_secs_f64();
                    let spin_cx = px + 28. + 10.0 * t;
                    let spin_cy = py + 26.5;
                    self.working_spinner.update(
                        (spin_cx, spin_cy),
                        12.0,
                        since + t * 0.133,
                        0.174,
                        0.0,
                        fade,
                    );
                } else {
                    self.working_spinner.hide();
                }
            }
            SiriPhase::Inactive => {
                self.working_spinner.hide();
            }
        }

        // ── Mini Chat Follow-up Thinking Spinner ──
        if let Some((sx, sy, elapsed, opacity)) = chat_spinner_pos {
            self.chat_spinner.update(
                (sx, sy),
                8.,
                if motion.reduced { 0.6 } else { elapsed },
                0.32,
                0.25,
                opacity,
            );
        } else {
            self.chat_spinner.hide();
        }

        // ── Glowing Cool-White / Ice-Blue Caret ──
        if caret_visible {
            let pulse_s = motion.caret_last_edit.elapsed().as_secs_f64();
            self.caret
                .update(caret_pos.0, caret_pos.1, caret_pos.2, pulse_s, 1.0);
        } else {
            self.caret.hide();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_holds_its_width_while_the_caret_becomes_a_dot() {
        assert_eq!(loading_width(0.06, false), PILL_W);
        assert_eq!(loading_width(0.08, false), WORKING_W);
        assert_eq!(loading_width(1.1, false), LOOKING_W);
        assert_eq!(loading_width(0., true), WORKING_W);
    }

    #[test]
    fn followup_rises_and_reply_settles_in_reading_order() {
        let samples = (0..=360)
            .map(|i| send_progress(i as f32 / 600.))
            .collect::<Vec<_>>();
        assert_eq!(samples[0], 0.);
        assert_eq!(samples[360], 1.);
        assert!(samples.windows(2).all(|s| s[0] <= s[1]));
        assert!(reply_progress(0.2, reply_delay(0)) > reply_progress(0.2, reply_delay(3)));
        assert_eq!(reply_progress(0.2, reply_delay(9)), 0.);
        assert_eq!(reply_progress(0.71, reply_delay(1000)), 1.);
    }

    #[test]
    fn moving_between_categories_retargets_one_highlight() {
        let mut motion = SpotlightMotion::new();
        motion.highlight(Some(2));
        assert_eq!(motion.selection_y.value, 2.);
        motion.selection_alpha.set(1.);
        motion.highlight(Some(1));
        assert_eq!(motion.selection_y.value, 2.);
        assert_eq!(motion.selection_y.target, 1.);
        motion.highlight(None);
        assert_eq!(motion.selection_alpha.target, 0.);
    }

    #[test]
    fn resting_panels_stop_requesting_full_rate_frames() {
        let mut motion = SpotlightMotion::new();
        motion.open_progress = 1.;
        assert!(!motion.advance(&SiriPhase::Inactive).0);
        motion.set_panel_target(Some((FILES_PANEL_W, FILES_PANEL_H, FILES_PANEL_R)));
        assert!(motion.advance(&SiriPhase::Inactive).0);
        for _ in 0..480 {
            motion.last_tick = Some(Instant::now() - std::time::Duration::from_secs_f64(1. / 480.));
            motion.advance(&SiriPhase::Inactive);
        }
        assert_eq!(motion.panel_w.value, FILES_PANEL_W);
        assert!(!motion.advance(&SiriPhase::Inactive).0);
    }

    #[test]
    fn working_pill_spring_undershoots_and_chat_spring_overshoots() {
        // Phase 1: 520 -> 148 with response=0.30, damping=0.80 must slightly undershoot 148 (~145).
        let mut w = Animated::at(PILL_W);
        w.target = WORKING_W;
        let s1 = Spring::from_response(0.30, 0.80);
        let mut min_w = PILL_W;
        for _ in 0..480 {
            w.advance(s1, 1.0 / 480.0);
            min_w = min_w.min(w.value);
        }
        assert!(
            min_w < WORKING_W - 1.0 && min_w > WORKING_W - 10.0,
            "expected subtle undershoot near 145pt, got {min_w:.2}"
        );
        assert!((w.value - WORKING_W).abs() < 0.2);

        // Phase 3: 148 -> 420 with response=0.42, damping=0.80 must slightly overshoot 420 (~424-426).
        let mut cw = Animated::at(WORKING_W);
        cw.target = CHAT_W;
        let s3 = Spring::from_response(0.42, 0.80);
        let mut max_w = WORKING_W;
        for _ in 0..600 {
            cw.advance(s3, 1.0 / 480.0);
            max_w = max_w.max(cw.value);
        }
        assert!(
            max_w > CHAT_W + 1.0 && max_w < CHAT_W + 10.0,
            "expected subtle overshoot near 424-426pt, got {max_w:.2}"
        );
        assert!((cw.value - CHAT_W).abs() < 0.2);
    }

    #[test]
    fn working_text_breathing_period_is_2_5_seconds() {
        let peak0 = working_text_alpha(0.0);
        let trough = working_text_alpha(1.25);
        let peak1 = working_text_alpha(2.50);
        assert!((peak0 - 0.90).abs() < 0.02);
        assert!((trough - 0.30).abs() < 0.02);
        assert!((peak1 - peak0).abs() < 1e-4);
    }
}
