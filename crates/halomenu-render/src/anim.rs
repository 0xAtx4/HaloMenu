use std::time::Instant;

use halomenu_core::{EasingMode, HoverTarget, MenuSession, Point};

/// Smoothly interpolates a single scalar between `from` and `to` over `duration_ms`.
#[derive(Debug, Clone, Copy)]
pub struct AnimScalar {
    from: f32,
    to: f32,
    start: Instant,
    duration_ms: u64,
    mode: EasingMode,
}

impl AnimScalar {
    pub fn constant(value: f32, now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            duration_ms: 0,
            mode: EasingMode::Linear,
        }
    }

    pub fn set_target(&mut self, target: f32, duration_ms: u64, mode: EasingMode, now: Instant) {
        if (self.to - target).abs() < 1e-4 {
            return;
        }
        let current = self.value(now);
        self.from = current;
        self.to = target;
        self.start = now;
        self.duration_ms = duration_ms;
        self.mode = mode;
    }

    pub fn value(&self, now: Instant) -> f32 {
        if self.duration_ms == 0 {
            return self.to;
        }
        let elapsed_ms = now.saturating_duration_since(self.start).as_secs_f32() * 1000.0;
        let t = (elapsed_ms / self.duration_ms as f32).clamp(0.0, 1.0);
        let e = self.mode.apply(t);
        self.from + (self.to - self.from) * e
    }

    pub fn is_active(&self, now: Instant) -> bool {
        if self.duration_ms == 0 {
            return false;
        }
        let elapsed_ms = now.saturating_duration_since(self.start).as_secs_f32() * 1000.0;
        elapsed_ms < self.duration_ms as f32 && (self.to - self.from).abs() > 1e-4
    }
}

/// Snapshot of interpolated visual parameters for the current frame.
#[derive(Debug, Clone)]
pub struct AnimSnapshot {
    /// 0.0 -> 1.0 overall open fade.
    pub open_alpha: f32,
    /// 0.0 -> 1.0 radial bloom / scale-in for current submenu level (supports slight overshoot).
    pub bloom: f32,
    /// Smoothly interpolated logical center of the active menu ring.
    pub center: Point,
    /// Per-child hover progress (`0.0..=1.0`).
    pub child_hover: Vec<f32>,
    /// Per-ancestor collapse progress (`0.0` = fully expanded ring, `1.0` = collapsed tight dot ring).
    pub ancestor_collapse: Vec<f32>,
    /// Center badge hover progress (`0.0..=1.0`).
    pub center_hover: f32,
    /// Active wedge highlight `(start_deg, end_deg, opacity)`.
    pub active_wedge: Option<(f64, f64, f32)>,
    /// Previous wedge fading out `(start_deg, end_deg, opacity)`.
    pub fading_wedge: Option<(f64, f64, f32)>,
    /// Center label fade-in opacity.
    pub label_alpha: f32,
    /// 0.0 while interactive; animates 0.0 -> 1.0 during leaf commit collapse/fade.
    pub commit_collapse: f32,
}

/// Tracks smooth Fly-Pie-style transitions across frames:
/// - open radial bloom (`EaseOutBack`)
/// - per-child hover easing (size, offset, border, color crossfade)
/// - sweeping wedge highlight fade
/// - **ancestor ring collapse** (`Root -> Submenu` rings stay alive and shrink inward!)
/// - **commit confirmation collapse** on leaf release
pub struct MenuAnimator {
    initialized: bool,
    last_path: Vec<usize>,
    open_alpha: AnimScalar,
    bloom: AnimScalar,
    center_x: AnimScalar,
    center_y: AnimScalar,
    child_hover: Vec<AnimScalar>,
    ancestor_collapse: Vec<AnimScalar>,
    center_hover: AnimScalar,
    active_wedge_range: Option<(f64, f64)>,
    active_wedge_alpha: AnimScalar,
    fading_wedge_range: Option<(f64, f64)>,
    fading_wedge_alpha: AnimScalar,
    last_label: Option<String>,
    label_alpha: AnimScalar,
    language: halomenu_core::Language,
}

impl Default for MenuAnimator {
    fn default() -> Self {
        Self::new()
    }
}

impl MenuAnimator {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            initialized: false,
            last_path: Vec::new(),
            open_alpha: AnimScalar::constant(0.0, now),
            bloom: AnimScalar::constant(0.0, now),
            center_x: AnimScalar::constant(0.0, now),
            center_y: AnimScalar::constant(0.0, now),
            child_hover: Vec::new(),
            ancestor_collapse: Vec::new(),
            center_hover: AnimScalar::constant(1.0, now),
            active_wedge_range: None,
            active_wedge_alpha: AnimScalar::constant(0.0, now),
            fading_wedge_range: None,
            fading_wedge_alpha: AnimScalar::constant(0.0, now),
            last_label: None,
            label_alpha: AnimScalar::constant(0.0, now),
            language: halomenu_core::Language::Zh,
        }
    }

    pub fn set_language(&mut self, lang: halomenu_core::Language) {
        self.language = lang;
    }

    pub fn reset(&mut self) {
        self.initialized = false;
        self.last_path.clear();
        self.child_hover.clear();
        self.ancestor_collapse.clear();
        self.active_wedge_range = None;
        self.fading_wedge_range = None;
        self.last_label = None;
    }

    /// Advances all targets to match `session` and returns the interpolated snapshot.
    pub fn sample(
        &mut self,
        session: &MenuSession,
        now: Instant,
        external_alpha: f32,
        commit_collapse: f32,
    ) -> AnimSnapshot {
        let theme = session.theme();
        let base_dur = theme.easing_duration_ms.max(140);
        let hover_dur = (base_dur * 2 / 3).clamp(80, 180);
        let child_count = session.active_node().children.len();
        let path = session.path_indices();
        let depth = path.len();
        let target_center = session.active_center();

        if !self.initialized || !session.is_revealed() {
            if session.is_revealed() {
                self.initialized = true;
                self.last_path = path.clone();
                self.open_alpha = AnimScalar::constant(0.18, now);
                self.open_alpha
                    .set_target(1.0, base_dur, EasingMode::EaseOutQuad, now);
                self.bloom = AnimScalar::constant(0.0, now);
                self.bloom
                    .set_target(1.0, base_dur + 30, EasingMode::EaseOutBack, now);
                self.center_x = AnimScalar::constant(target_center.x as f32, now);
                self.center_y = AnimScalar::constant(target_center.y as f32, now);
                self.child_hover = (0..child_count)
                    .map(|_| AnimScalar::constant(0.0, now))
                    .collect();
                self.ancestor_collapse = (0..depth)
                    .map(|_| AnimScalar::constant(1.0, now))
                    .collect();
                self.center_hover = AnimScalar::constant(1.0, now);
                self.active_wedge_range = None;
                self.fading_wedge_range = None;
                self.active_wedge_alpha = AnimScalar::constant(0.0, now);
                self.fading_wedge_alpha = AnimScalar::constant(0.0, now);
                self.last_label = None;
                self.label_alpha = AnimScalar::constant(0.0, now);
            } else {
                return AnimSnapshot {
                    open_alpha: 0.0,
                    bloom: 0.0,
                    center: target_center,
                    child_hover: vec![0.0; child_count],
                    ancestor_collapse: vec![1.0; depth],
                    center_hover: 1.0,
                    active_wedge: None,
                    fading_wedge: None,
                    label_alpha: 0.0,
                    commit_collapse,
                };
            }
        }

        // Submenu drill-in / return transition: keep centers locked immediately
        // so neither the ancestor ring nor the new submenu slides across screen.
        if path != self.last_path {
            let prev_depth = self.last_path.len();
            self.last_path = path;
            self.center_x = AnimScalar::constant(target_center.x as f32, now);
            self.center_y = AnimScalar::constant(target_center.y as f32, now);
            self.bloom = AnimScalar::constant(0.0, now);
            self.bloom
                .set_target(1.0, base_dur + 20, EasingMode::EaseOutBack, now);
            self.child_hover = (0..child_count)
                .map(|_| AnimScalar::constant(0.0, now))
                .collect();

            // Animate ancestor rings collapsing smoothly from 0.0 (expanded) -> 1.0 (tucked)!
            let collapse_dur = base_dur + 60;
            if depth > prev_depth {
                self.ancestor_collapse.resize_with(depth, || {
                    let mut a = AnimScalar::constant(0.0, now);
                    a.set_target(1.0, collapse_dur, EasingMode::EaseOut, now);
                    a
                });
                for a in &mut self.ancestor_collapse {
                    a.set_target(1.0, collapse_dur, EasingMode::EaseOut, now);
                }
            } else {
                self.ancestor_collapse.truncate(depth);
            }

            self.fading_wedge_range = self.active_wedge_range;
            self.fading_wedge_alpha = AnimScalar::constant(self.active_wedge_alpha.value(now), now);
            self.fading_wedge_alpha
                .set_target(0.0, hover_dur, EasingMode::EaseOutQuad, now);
            self.active_wedge_range = None;
            self.active_wedge_alpha = AnimScalar::constant(0.0, now);
        } else {
            self.center_x
                .set_target(target_center.x as f32, hover_dur, EasingMode::EaseOutQuad, now);
            self.center_y
                .set_target(target_center.y as f32, hover_dur, EasingMode::EaseOutQuad, now);
        }

        if self.child_hover.len() != child_count {
            self.child_hover
                .resize_with(child_count, || AnimScalar::constant(0.0, now));
        }

        // Update hover targets for center and every child.
        let hover = session.hover();
        let hovered_child = match hover {
            HoverTarget::Child(i) => Some(i),
            _ => None,
        };
        for (i, anim) in self.child_hover.iter_mut().enumerate() {
            let target = if hovered_child == Some(i) { 1.0 } else { 0.0 };
            anim.set_target(target, hover_dur, EasingMode::EaseOutQuad, now);
        }
        self.center_hover.set_target(
            if matches!(hover, HoverTarget::Center) {
                1.0
            } else {
                0.0
            },
            hover_dur,
            EasingMode::EaseOutQuad,
            now,
        );

        // Smooth wedge highlight sweep.
        let new_range = session.hovered_wedge_range();
        if new_range != self.active_wedge_range {
            if self.active_wedge_range.is_some() {
                self.fading_wedge_range = self.active_wedge_range;
                self.fading_wedge_alpha =
                    AnimScalar::constant(self.active_wedge_alpha.value(now), now);
                self.fading_wedge_alpha
                    .set_target(0.0, hover_dur, EasingMode::EaseOutQuad, now);
            }
            self.active_wedge_range = new_range;
            self.active_wedge_alpha = AnimScalar::constant(0.0, now);
            if new_range.is_some() {
                self.active_wedge_alpha
                    .set_target(1.0, hover_dur, EasingMode::EaseOutQuad, now);
            }
        }

        // Smooth center label crossfade.
        let cur_label = match hover {
            HoverTarget::Child(idx) => session
                .active_node()
                .children
                .get(idx)
                .map(|c| c.name.clone()),
            HoverTarget::Parent => Some(
                if self.language.is_en() {
                    "Back"
                } else {
                    "返回"
                }
                .to_string(),
            ),
            HoverTarget::Center => None,
        };
        if cur_label != self.last_label {
            self.last_label = cur_label.clone();
            self.label_alpha = AnimScalar::constant(0.0, now);
            if cur_label.is_some() {
                self.label_alpha
                    .set_target(1.0, hover_dur, EasingMode::EaseOutQuad, now);
            }
        }

        let active_wedge = self
            .active_wedge_range
            .map(|(s, e)| (s, e, self.active_wedge_alpha.value(now)));
        let fading_wedge = self.fading_wedge_range.and_then(|(s, e)| {
            let a = self.fading_wedge_alpha.value(now);
            (a > 0.01).then_some((s, e, a))
        });

        AnimSnapshot {
            open_alpha: (self.open_alpha.value(now) * external_alpha).clamp(0.0, 1.0),
            bloom: self.bloom.value(now),
            center: Point::new(
                self.center_x.value(now) as f64,
                self.center_y.value(now) as f64,
            ),
            child_hover: self.child_hover.iter().map(|a| a.value(now)).collect(),
            ancestor_collapse: self.ancestor_collapse.iter().map(|a| a.value(now)).collect(),
            center_hover: self.center_hover.value(now),
            active_wedge,
            fading_wedge,
            label_alpha: self.label_alpha.value(now),
            commit_collapse: commit_collapse.clamp(0.0, 1.0),
        }
    }

    pub fn is_animating(&self, now: Instant) -> bool {
        if !self.initialized {
            return false;
        }
        self.open_alpha.is_active(now)
            || self.bloom.is_active(now)
            || self.center_x.is_active(now)
            || self.center_y.is_active(now)
            || self.center_hover.is_active(now)
            || self.active_wedge_alpha.is_active(now)
            || self.fading_wedge_alpha.is_active(now)
            || self.label_alpha.is_active(now)
            || self.child_hover.iter().any(|a| a.is_active(now))
            || self.ancestor_collapse.iter().any(|a| a.is_active(now))
    }
}
