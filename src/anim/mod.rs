pub mod anim_box;
pub mod easing;
pub mod shader;
pub mod sliding_indicator;
pub mod spring;
pub mod stagger;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

pub use anim_box::AnimBox;
pub use easing::EasingCurve;
pub use sliding_indicator::SlidingIndicator;
pub use spring::SpringParams;
#[allow(unused_imports)]
pub use stagger::StaggerController;

/// Built-in panel transition styles configurable from `config.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnimKind {
    #[default]
    SpringDrop,
    #[serde(rename = "hinge-3d")]
    Hinge3d,
    PopOrigin,
    SlideEdge,
    Fade,
    /// Custom GLSL fragment shader transition via transient `gtk4::GLArea` (falls back to `SpringDrop` on error).
    Shader,
    None,
}

/// Edge direction for `slide-edge` transitions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlideEdge {
    #[default]
    Auto,
    Top,
    Bottom,
    Left,
    Right,
}

/// Motion law driving a transition (`SpringSolver` or duration-based `EasingCurve`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnimMotion {
    Spring(SpringParams),
    Timed {
        curve: EasingCurve,
        duration_secs: f64,
    },
}

/// Single open or close transition specification in `config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransitionSpec {
    pub kind: AnimKind,
    /// Named preset from `animations.spring_presets` (`bento`, `snappy`, `bouncy`, `silky`, ...).
    pub spring: Option<String>,
    /// Optional inline spring parameter override.
    pub spring_params: Option<SpringParams>,
    /// If set, drives the transition with an easing curve instead of spring physics.
    pub easing: Option<EasingCurve>,
    /// Duration in milliseconds when `easing` is used.
    pub duration_ms: Option<u32>,
    pub from_x: Option<f32>,
    pub from_y: Option<f32>,
    pub from_scale: Option<f32>,
    pub origin_x: Option<f32>,
    pub origin_y: Option<f32>,
    pub rotate_x: Option<f32>,
    pub rotate_z: Option<f32>,
    pub perspective: Option<f32>,
    pub edge: SlideEdge,
    /// Shader filename for Fase 2 (`kind: "shader"`).
    pub shader: Option<String>,
}

impl Default for TransitionSpec {
    fn default() -> Self {
        Self::default_open()
    }
}

impl TransitionSpec {
    pub fn default_open() -> Self {
        Self {
            kind: AnimKind::SpringDrop,
            spring: Some("bento".to_owned()),
            spring_params: None,
            easing: None,
            duration_ms: None,
            from_x: None,
            from_y: None,
            from_scale: None,
            origin_x: None,
            origin_y: None,
            rotate_x: None,
            rotate_z: None,
            perspective: None,
            edge: SlideEdge::Auto,
            shader: None,
        }
    }

    pub fn default_close() -> Self {
        Self {
            kind: AnimKind::SpringDrop,
            spring: Some("snappy".to_owned()),
            spring_params: None,
            easing: None,
            duration_ms: None,
            from_x: None,
            from_y: None,
            from_scale: None,
            origin_x: None,
            origin_y: None,
            rotate_x: None,
            rotate_z: None,
            perspective: None,
            edge: SlideEdge::Auto,
            shader: None,
        }
    }
}

/// Pair of open/close transition specs for a panel (or `"default"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelAnimConfig {
    pub open: TransitionSpec,
    pub close: TransitionSpec,
}

impl Default for PanelAnimConfig {
    fn default() -> Self {
        Self {
            open: TransitionSpec::default_open(),
            close: TransitionSpec::default_close(),
        }
    }
}

/// Fully resolved transform endpoints and physics law consumed by [`AnimBox`].
#[derive(Debug, Clone, PartialEq)]
pub struct AnimTransformSpec {
    pub motion: AnimMotion,
    pub from_tx: f32,
    pub from_ty: f32,
    /// When `Some`, translates by the widget's allocated width/height along the chosen edge.
    pub slide_edge: Option<SlideEdge>,
    pub from_scale_x: f32,
    pub from_scale_y: f32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub from_rotate_x: f32,
    pub from_rotate_z: f32,
    pub perspective: f32,
    pub from_opacity: f32,
    /// Optional GLSL fragment shader filename (`kind: "shader"`).
    /// When set, `AnimBox` uses a transient `GLArea` and falls back to the spring-drop
    /// fields above if compilation or GL initialization fails.
    pub shader: Option<String>,
    pub instant: bool,
}

impl Default for AnimTransformSpec {
    fn default() -> Self {
        Self {
            motion: AnimMotion::Spring(SpringParams::bento()),
            from_tx: 0.0,
            from_ty: -20.0,
            slide_edge: None,
            from_scale_x: 0.95,
            from_scale_y: 0.95,
            origin_x: 0.5,
            origin_y: 0.0,
            from_rotate_x: 0.0,
            from_rotate_z: 0.0,
            perspective: 0.0,
            from_opacity: 0.0,
            shader: None,
            instant: false,
        }
    }
}

/// Resolved open/close animation pair ready to apply to an [`AnimBox`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPanelAnim {
    pub open: AnimTransformSpec,
    pub close: AnimTransformSpec,
    pub speed_multiplier: f64,
}

impl Default for ResolvedPanelAnim {
    fn default() -> Self {
        Self {
            open: AnimTransformSpec::default(),
            close: AnimTransformSpec {
                motion: AnimMotion::Spring(SpringParams::snappy()),
                from_ty: -14.0,
                from_scale_x: 0.96,
                from_scale_y: 0.96,
                ..AnimTransformSpec::default()
            },
            speed_multiplier: 1.0,
        }
    }
}

/// Configuration for the sliding pill indicator on workspaces & folder tabs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceIndicatorConfig {
    pub enabled: bool,
    pub spring: String,
    /// Maximum horizontal velocity stretch ratio (`0.0..=0.45`, e.g. `0.16` = 16%).
    pub stretch: f64,
}

impl Default for WorkspaceIndicatorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            spring: "bento".to_owned(),
            stretch: 0.20,
        }
    }
}

/// Configuration for staggered Bento card entrance cascades.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StaggerConfig {
    pub enabled: bool,
    pub delay_ms: u32,
    pub max_items: usize,
    pub offset_y_px: f32,
}

impl Default for StaggerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            delay_ms: 30,
            max_items: 10,
            offset_y_px: 12.0,
        }
    }
}

/// Top-level `animations` configuration block in `config.json`.
/// Fully backwards-compatible with v0.3 configs that only specify `enabled` / `reveal_duration_ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationsConfig {
    pub enabled: bool,
    pub reduce_motion: bool,
    pub speed_multiplier: f64,
    /// Legacy revealer duration kept for compatibility with v0.3 configs.
    pub reveal_duration_ms: u32,
    pub spring_presets: HashMap<String, SpringParams>,
    pub workspace_indicator: WorkspaceIndicatorConfig,
    pub stagger: StaggerConfig,
    pub panels: HashMap<String, PanelAnimConfig>,
}

impl Default for AnimationsConfig {
    fn default() -> Self {
        let mut spring_presets = HashMap::new();
        spring_presets.insert("bento".to_owned(), SpringParams::bento());
        spring_presets.insert("snappy".to_owned(), SpringParams::snappy());
        spring_presets.insert("bouncy".to_owned(), SpringParams::bouncy());
        spring_presets.insert("mochi".to_owned(), SpringParams::mochi());
        spring_presets.insert("silky".to_owned(), SpringParams::silky());

        let mut panels = HashMap::new();
        panels.insert("default".to_owned(), PanelAnimConfig::default());

        Self {
            enabled: true,
            reduce_motion: false,
            speed_multiplier: 1.0,
            reveal_duration_ms: 340,
            spring_presets,
            workspace_indicator: WorkspaceIndicatorConfig::default(),
            stagger: StaggerConfig::default(),
            panels,
        }
    }
}

impl AnimationsConfig {
    pub fn sanitize(mut self) -> Self {
        if !self.speed_multiplier.is_finite() {
            self.speed_multiplier = 1.0;
        }
        self.speed_multiplier = self.speed_multiplier.clamp(0.25, 4.0);
        self.reveal_duration_ms = self.reveal_duration_ms.clamp(0, 1000);

        if !self.workspace_indicator.stretch.is_finite() {
            self.workspace_indicator.stretch = 0.16;
        }
        self.workspace_indicator.stretch = self.workspace_indicator.stretch.clamp(0.0, 0.45);
        self.stagger.delay_ms = self.stagger.delay_ms.clamp(0, 120);
        self.stagger.max_items = self.stagger.max_items.clamp(0, 24);
        if !self.stagger.offset_y_px.is_finite() {
            self.stagger.offset_y_px = 10.0;
        }
        self.stagger.offset_y_px = self.stagger.offset_y_px.clamp(0.0, 64.0);

        // Ensure built-in spring presets always exist while respecting user overrides.
        self.spring_presets
            .entry("bento".to_owned())
            .or_insert_with(SpringParams::bento);
        self.spring_presets
            .entry("snappy".to_owned())
            .or_insert_with(SpringParams::snappy);
        self.spring_presets
            .entry("bouncy".to_owned())
            .or_insert_with(SpringParams::bouncy);
        self.spring_presets
            .entry("mochi".to_owned())
            .or_insert_with(SpringParams::mochi);
        self.spring_presets
            .entry("silky".to_owned())
            .or_insert_with(SpringParams::silky);

        for params in self.spring_presets.values_mut() {
            *params = params.sanitize();
        }

        self.panels
            .entry("default".to_owned())
            .or_default();

        self
    }

    /// Resolves a lightweight entrance transform (`translateY(10px -> 0)` + `opacity`)
    /// for staggered Bento cards inside a panel.
    #[allow(dead_code)]
    pub fn resolve_stagger_item(&self) -> ResolvedPanelAnim {
        let instant = !self.enabled || self.reduce_motion || !self.stagger.enabled;
        let open = AnimTransformSpec {
            motion: AnimMotion::Spring(self.resolve_spring(Some("snappy"), SpringParams::snappy())),
            from_tx: 0.0,
            from_ty: self.stagger.offset_y_px,
            slide_edge: None,
            from_scale_x: 0.98,
            from_scale_y: 0.98,
            origin_x: 0.5,
            origin_y: 0.0,
            from_rotate_x: 0.0,
            from_rotate_z: 0.0,
            perspective: 0.0,
            from_opacity: 0.0,
            shader: None,
            instant,
        };
        let close = AnimTransformSpec {
            instant: true,
            ..open.clone()
        };
        ResolvedPanelAnim {
            open,
            close,
            speed_multiplier: self.speed_multiplier,
        }
    }

    /// Resolves open/close animation for OSD pills (pop-origin with snappy spring by default).
    #[allow(dead_code)]
    pub fn resolve_osd(&self, at_bottom: bool) -> ResolvedPanelAnim {
        if self.panels.contains_key("osd") {
            return self.resolve_panel("osd", at_bottom, 0.5);
        }
        let open = self.resolve_transition(
            &TransitionSpec {
                kind: AnimKind::PopOrigin,
                spring: Some("snappy".to_owned()),
                from_scale: Some(0.90),
                from_y: Some(if at_bottom { 12.0 } else { -12.0 }),
                ..TransitionSpec::default_open()
            },
            false,
            at_bottom,
            0.5,
        );
        let close = self.resolve_transition(
            &TransitionSpec {
                kind: AnimKind::SpringDrop,
                spring: Some("snappy".to_owned()),
                from_scale: Some(0.94),
                from_y: Some(if at_bottom { 10.0 } else { -10.0 }),
                ..TransitionSpec::default_close()
            },
            true,
            at_bottom,
            0.5,
        );
        ResolvedPanelAnim {
            open,
            close,
            speed_multiplier: self.speed_multiplier,
        }
    }

    /// Resolves open/close animation for notification toasts sliding in from their screen edge.
    #[allow(dead_code)]
    pub fn resolve_toast(&self, from_right: bool, from_bottom: bool) -> ResolvedPanelAnim {
        if self.panels.contains_key("toasts") {
            return self.resolve_panel("toasts", from_bottom, if from_right { 1.0 } else { 0.0 });
        }
        if self.panels.contains_key("toast") {
            return self.resolve_panel("toast", from_bottom, if from_right { 1.0 } else { 0.0 });
        }
        let x_off = if from_right { 26.0 } else { -26.0 };
        let ox = if from_right { 1.0 } else { 0.0 };
        let open = self.resolve_transition(
            &TransitionSpec {
                kind: AnimKind::SpringDrop,
                spring: Some("bento".to_owned()),
                from_x: Some(x_off),
                from_y: Some(0.0),
                from_scale: Some(0.95),
                origin_x: Some(ox),
                ..TransitionSpec::default_open()
            },
            false,
            from_bottom,
            ox,
        );
        let close = self.resolve_transition(
            &TransitionSpec {
                kind: AnimKind::SpringDrop,
                spring: Some("snappy".to_owned()),
                from_x: Some(x_off),
                from_y: Some(0.0),
                from_scale: Some(0.96),
                origin_x: Some(ox),
                ..TransitionSpec::default_close()
            },
            true,
            from_bottom,
            ox,
        );
        ResolvedPanelAnim {
            open,
            close,
            speed_multiplier: self.speed_multiplier,
        }
    }

    /// Effective revealer duration for legacy `gtk4::Revealer`-based panels.
    #[allow(dead_code)]
    pub fn effective_reveal_ms(&self) -> u32 {
        if !self.enabled {
            0
        } else if self.reduce_motion {
            self.reveal_duration_ms.min(120)
        } else {
            ((f64::from(self.reveal_duration_ms)) / self.speed_multiplier)
                .round()
                .clamp(0.0, 1000.0) as u32
        }
    }

    pub fn resolve_spring(&self, name: Option<&str>, fallback: SpringParams) -> SpringParams {
        name.and_then(|key| self.spring_presets.get(key))
            .copied()
            .unwrap_or(fallback)
            .sanitize()
    }

    /// Resolves open & close [`AnimTransformSpec`] for a named panel (`"control_center"`, `"wifi"`, ...),
    /// adapting vertical direction and transform origin automatically when the bar is at the bottom.
    pub fn resolve_panel(
        &self,
        panel_name: &str,
        bar_at_bottom: bool,
        default_origin_x: f32,
    ) -> ResolvedPanelAnim {
        let panel_cfg = self
            .panels
            .get(panel_name)
            .or_else(|| self.panels.get("default"))
            .cloned()
            .unwrap_or_default();

        ResolvedPanelAnim {
            open: self.resolve_transition(
                &panel_cfg.open,
                false,
                bar_at_bottom,
                default_origin_x,
            ),
            close: self.resolve_transition(
                &panel_cfg.close,
                true,
                bar_at_bottom,
                default_origin_x,
            ),
            speed_multiplier: self.speed_multiplier,
        }
    }

    fn resolve_transition(
        &self,
        spec: &TransitionSpec,
        is_close: bool,
        bar_at_bottom: bool,
        default_origin_x: f32,
    ) -> AnimTransformSpec {
        let default_origin_y = if bar_at_bottom { 1.0 } else { 0.0 };
        let y_sign: f32 = if bar_at_bottom { 1.0 } else { -1.0 };

        if !self.enabled || spec.kind == AnimKind::None {
            return AnimTransformSpec {
                origin_x: spec.origin_x.unwrap_or(default_origin_x).clamp(0.0, 1.0),
                origin_y: spec.origin_y.unwrap_or(default_origin_y).clamp(0.0, 1.0),
                from_tx: 0.0,
                from_ty: 0.0,
                slide_edge: None,
                from_scale_x: 1.0,
                from_scale_y: 1.0,
                from_rotate_x: 0.0,
                from_rotate_z: 0.0,
                perspective: 0.0,
                from_opacity: 0.0,
                shader: None,
                instant: true,
                motion: AnimMotion::Spring(SpringParams::snappy()),
            };
        }

        // Reduce-motion accessibility mode: pure gentle fade with zero spatial movement.
        if self.reduce_motion {
            return AnimTransformSpec {
                motion: AnimMotion::Timed {
                    curve: EasingCurve::EaseOutCubic,
                    duration_secs: if is_close { 0.11 } else { 0.14 },
                },
                from_tx: 0.0,
                from_ty: 0.0,
                slide_edge: None,
                from_scale_x: 1.0,
                from_scale_y: 1.0,
                origin_x: default_origin_x,
                origin_y: default_origin_y,
                from_rotate_x: 0.0,
                from_rotate_z: 0.0,
                perspective: 0.0,
                from_opacity: 0.0,
                shader: None,
                instant: false,
            };
        }

        let origin_x = spec.origin_x.unwrap_or(default_origin_x).clamp(0.0, 1.0);
        let origin_y = spec.origin_y.unwrap_or(default_origin_y).clamp(0.0, 1.0);

        if spec.kind == AnimKind::Shader {
            let shader_name = spec
                .shader
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);

            let shader_motion = if let Some(curve) = spec.easing {
                let ms = spec.duration_ms.unwrap_or(if is_close { 200 } else { 240 });
                AnimMotion::Timed {
                    curve,
                    duration_secs: (f64::from(ms.clamp(
                        shader::MIN_SHADER_DURATION_MS,
                        shader::MAX_SHADER_DURATION_MS,
                    ))) / 1000.0,
                }
            } else if let Some(ms) = spec.duration_ms {
                // Shaders typically apply their own internal easing (`smoothstep` / `pow`).
                AnimMotion::Timed {
                    curve: EasingCurve::Linear,
                    duration_secs: (f64::from(ms.clamp(
                        shader::MIN_SHADER_DURATION_MS,
                        shader::MAX_SHADER_DURATION_MS,
                    ))) / 1000.0,
                }
            } else if spec.spring.is_some() || spec.spring_params.is_some() {
                let fallback = if is_close {
                    SpringParams::snappy()
                } else {
                    SpringParams::bento()
                };
                let params = spec
                    .spring_params
                    .map(SpringParams::sanitize)
                    .unwrap_or_else(|| self.resolve_spring(spec.spring.as_deref(), fallback));
                AnimMotion::Spring(params)
            } else {
                AnimMotion::Timed {
                    curve: EasingCurve::Linear,
                    duration_secs: if is_close { 0.20 } else { 0.24 },
                }
            };

            let def_y = if is_close { 14.0 } else { 20.0 } * y_sign;
            let def_scale = if is_close { 0.96 } else { 0.95 };
            return AnimTransformSpec {
                motion: shader_motion,
                from_tx: spec.from_x.unwrap_or(0.0),
                from_ty: spec.from_y.unwrap_or(def_y),
                slide_edge: None,
                from_scale_x: spec.from_scale.unwrap_or(def_scale).clamp(0.5, 1.3),
                from_scale_y: spec.from_scale.unwrap_or(def_scale).clamp(0.5, 1.3),
                origin_x,
                origin_y,
                from_rotate_x: 0.0,
                from_rotate_z: 0.0,
                perspective: 0.0,
                from_opacity: 0.0,
                shader: shader_name,
                instant: false,
            };
        }

        let kind_default_spring = match spec.kind {
            AnimKind::PopOrigin => SpringParams::bouncy(),
            AnimKind::SlideEdge => SpringParams::silky(),
            _ if is_close => SpringParams::snappy(),
            _ => SpringParams::bento(),
        };

        let motion = if let Some(curve) = spec.easing {
            let ms = spec.duration_ms.unwrap_or(if is_close { 170 } else { 220 });
            AnimMotion::Timed {
                curve,
                duration_secs: (f64::from(ms.clamp(20, 2000))) / 1000.0,
            }
        } else {
            let params = spec
                .spring_params
                .map(SpringParams::sanitize)
                .unwrap_or_else(|| {
                    self.resolve_spring(spec.spring.as_deref(), kind_default_spring)
                });
            AnimMotion::Spring(params)
        };

        match spec.kind {
            AnimKind::SpringDrop => {
                let def_y = if is_close { 14.0 } else { 20.0 } * y_sign;
                let def_scale = if is_close { 0.96 } else { 0.95 };
                let scale = spec.from_scale.unwrap_or(def_scale).clamp(0.5, 1.3);
                AnimTransformSpec {
                    motion,
                    from_tx: spec.from_x.unwrap_or(0.0),
                    from_ty: spec.from_y.unwrap_or(def_y),
                    slide_edge: None,
                    from_scale_x: scale,
                    from_scale_y: scale,
                    origin_x,
                    origin_y,
                    from_rotate_x: spec.rotate_x.unwrap_or(0.0),
                    from_rotate_z: spec.rotate_z.unwrap_or(0.0),
                    perspective: spec.perspective.unwrap_or(0.0),
                    from_opacity: 0.0,
                    shader: None,
                    instant: false,
                }
            }
            AnimKind::Hinge3d => {
                let def_y = 10.0 * y_sign;
                let def_rx = if bar_at_bottom { 18.0 } else { -18.0 };
                let scale = spec.from_scale.unwrap_or(0.97).clamp(0.5, 1.3);
                AnimTransformSpec {
                    motion,
                    from_tx: spec.from_x.unwrap_or(0.0),
                    from_ty: spec.from_y.unwrap_or(def_y),
                    slide_edge: None,
                    from_scale_x: scale,
                    from_scale_y: scale,
                    origin_x,
                    origin_y,
                    from_rotate_x: spec.rotate_x.unwrap_or(def_rx),
                    from_rotate_z: spec.rotate_z.unwrap_or(0.0),
                    perspective: spec.perspective.unwrap_or(900.0).clamp(100.0, 4000.0),
                    from_opacity: 0.0,
                    shader: None,
                    instant: false,
                }
            }
            AnimKind::PopOrigin => {
                let def_scale = if is_close { 0.88 } else { 0.84 };
                let scale = spec.from_scale.unwrap_or(def_scale).clamp(0.4, 1.3);
                AnimTransformSpec {
                    motion,
                    from_tx: spec.from_x.unwrap_or(0.0),
                    from_ty: spec.from_y.unwrap_or(6.0 * y_sign),
                    slide_edge: None,
                    from_scale_x: scale,
                    from_scale_y: scale,
                    origin_x,
                    origin_y,
                    from_rotate_x: spec.rotate_x.unwrap_or(0.0),
                    from_rotate_z: spec.rotate_z.unwrap_or(0.0),
                    perspective: spec.perspective.unwrap_or(0.0),
                    from_opacity: 0.0,
                    shader: None,
                    instant: false,
                }
            }
            AnimKind::SlideEdge => {
                let edge = match spec.edge {
                    SlideEdge::Auto => {
                        if bar_at_bottom {
                            SlideEdge::Bottom
                        } else {
                            SlideEdge::Top
                        }
                    }
                    explicit => explicit,
                };
                AnimTransformSpec {
                    motion,
                    from_tx: spec.from_x.unwrap_or(0.0),
                    from_ty: spec.from_y.unwrap_or(0.0),
                    slide_edge: Some(edge),
                    from_scale_x: 1.0,
                    from_scale_y: 1.0,
                    origin_x,
                    origin_y,
                    from_rotate_x: 0.0,
                    from_rotate_z: 0.0,
                    perspective: 0.0,
                    from_opacity: 0.0,
                    shader: None,
                    instant: false,
                }
            }
            AnimKind::Fade => AnimTransformSpec {
                motion,
                from_tx: 0.0,
                from_ty: 0.0,
                slide_edge: None,
                from_scale_x: 1.0,
                from_scale_y: 1.0,
                origin_x,
                origin_y,
                from_rotate_x: 0.0,
                from_rotate_z: 0.0,
                perspective: 0.0,
                from_opacity: 0.0,
                shader: None,
                instant: false,
            },
            AnimKind::None | AnimKind::Shader => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_all_presets_and_adapts_bottom_bar_direction() {
        let mut cfg = AnimationsConfig::default();
        cfg.panels.insert(
            "hinge_panel".to_owned(),
            PanelAnimConfig {
                open: TransitionSpec {
                    kind: AnimKind::Hinge3d,
                    ..TransitionSpec::default_open()
                },
                close: TransitionSpec {
                    kind: AnimKind::PopOrigin,
                    ..TransitionSpec::default_close()
                },
            },
        );
        cfg = cfg.sanitize();

        let top = cfg.resolve_panel("hinge_panel", false, 0.9);
        assert_eq!(top.open.perspective, 900.0);
        assert!(top.open.from_rotate_x < 0.0);
        assert_eq!(top.open.origin_y, 0.0);
        assert_eq!(top.close.from_scale_x, 0.88);

        let bottom = cfg.resolve_panel("hinge_panel", true, 0.9);
        assert!(bottom.open.from_rotate_x > 0.0);
        assert_eq!(bottom.open.origin_y, 1.0);
    }

    #[test]
    fn resolves_shader_transition_with_duration_or_spring_and_respects_reduce_motion() {
        let raw = r#"{
            "enabled": true,
            "reduce_motion": false,
            "panels": {
                "wifi": {
                    "open":  { "kind": "hinge-3d", "spring": "bento" },
                    "close": { "kind": "shader", "shader": "genie-up.glsl", "duration_ms": 220 }
                },
                "launcher": {
                    "open":  { "kind": "shader", "shader": "pixel-dissolve.glsl", "spring": "bouncy" },
                    "close": { "kind": "shader", "shader": "crt-collapse.glsl", "duration_ms": 200 }
                }
            }
        }"#;
        let mut cfg: AnimationsConfig = serde_json::from_str::<AnimationsConfig>(raw)
            .unwrap()
            .sanitize();

        let wifi = cfg.resolve_panel("wifi", false, 0.85);
        assert_eq!(wifi.close.shader.as_deref(), Some("genie-up.glsl"));
        assert!(matches!(
            wifi.close.motion,
            AnimMotion::Timed {
                curve: EasingCurve::Linear,
                duration_secs
            } if (duration_secs - 0.22).abs() < 1e-6
        ));

        let launcher = cfg.resolve_panel("launcher", false, 0.5);
        assert_eq!(launcher.open.shader.as_deref(), Some("pixel-dissolve.glsl"));
        assert!(matches!(launcher.open.motion, AnimMotion::Spring(_)));

        cfg.reduce_motion = true;
        let reduced = cfg.resolve_panel("wifi", false, 0.85);
        assert!(reduced.close.shader.is_none());
    }

    #[test]
    fn reduce_motion_and_disabled_flags_override_panel_specs() {
        let mut cfg = AnimationsConfig {
            reduce_motion: true,
            ..AnimationsConfig::default()
        }
        .sanitize();

        let reduced = cfg.resolve_panel("default", false, 0.5);
        assert!(!reduced.open.instant);
        assert_eq!(reduced.open.from_ty, 0.0);
        assert_eq!(reduced.open.from_scale_x, 1.0);
        assert!(matches!(reduced.open.motion, AnimMotion::Timed { .. }));

        cfg.enabled = false;
        let disabled = cfg.resolve_panel("default", false, 0.5);
        assert!(disabled.open.instant);
        assert_eq!(cfg.effective_reveal_ms(), 0);
    }
}
