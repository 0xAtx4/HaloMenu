use std::time::{Duration, Instant};

use crate::geometry::{
    Point, WedgeBoundaries, WedgeHit, angle_between_deg, angle_deg_from_delta, clamp_to_bounds,
    compute_item_angles, compute_separator_angles, hit_test_wedge, idealize_trace, normalize_deg,
};
use crate::model::{BehaviorSettings, GestureSettings, ItemType};
use crate::theme::Theme;

/// Resolved runtime node ready for geometry, interaction, and rendering.
#[derive(Debug, Clone)]
pub struct ResolvedMenuNode {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub item_type: ItemType,
    pub data: String,
    pub angle: f64,
    pub show_label: bool,
    pub children: Vec<ResolvedMenuNode>,
}

impl ResolvedMenuNode {
    pub fn is_submenu(&self) -> bool {
        !self.children.is_empty()
    }

    pub fn is_leaf_action(&self) -> bool {
        self.children.is_empty() && !self.item_type.is_submenu_type()
    }

    /// Recursively normalizes IDs and deterministic polar angles.
    pub fn normalize(&mut self) {
        self.id = "/".to_string();
        self.angle = 0.0;
        Self::normalize_children(&mut self.children, "", None);
    }

    fn normalize_children(
        children: &mut [ResolvedMenuNode],
        parent_id: &str,
        parent_angle: Option<f64>,
    ) {
        if children.is_empty() {
            return;
        }
        let fixed: Vec<f64> = children.iter().map(|c| c.angle).collect();
        let computed = compute_item_angles(&fixed, parent_angle);
        for (idx, child) in children.iter_mut().enumerate() {
            child.angle = computed[idx];
            child.id = format!("{parent_id}/{idx}");
            let back_angle = normalize_deg(child.angle + 180.0);
            Self::normalize_children(&mut child.children, &child.id, Some(back_angle));
        }
    }

    pub fn at_path(&self, path: &[usize]) -> &ResolvedMenuNode {
        let mut node = self;
        for &idx in path {
            node = &node.children[idx];
        }
        node
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
    pub button_left: bool,
    pub button_right: bool,
    pub button_middle: bool,
}

impl Modifiers {
    pub fn any_modifier_key(self) -> bool {
        self.ctrl || self.shift || self.alt || self.super_key
    }

    pub fn any_gesture_button(self) -> bool {
        self.button_left || self.button_middle || self.button_right
    }

    pub fn is_gesture_active(self, hover_mode: bool) -> bool {
        hover_mode || self.any_gesture_button() || self.any_modifier_key()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone)]
pub enum InputEvent {
    PointerMove {
        pos: Point,
        mods: Modifiers,
        now: Instant,
    },
    ButtonDown {
        button: MouseButton,
        pos: Point,
        mods: Modifiers,
        now: Instant,
    },
    ButtonUp {
        button: MouseButton,
        pos: Point,
        mods: Modifiers,
        now: Instant,
    },
    KeyEscape,
    ModifierReleased {
        pos: Point,
        mods: Modifiers,
        now: Instant,
    },
    Tick {
        now: Instant,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionCommand {
    /// Menu hovered child changed (None = center, Some(idx) = child index).
    HoverChanged {
        child_index: Option<usize>,
        parent_hovered: bool,
    },
    /// Execute a leaf item action and close.
    ExecuteAction {
        id: String,
        name: String,
        item_type: ItemType,
        data: String,
        via_gesture: bool,
    },
    /// Close menu without triggering an action.
    Cancel,
    /// Menu became visible (after optional display timeout).
    Reveal,
    /// Need redraw.
    Redraw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverTarget {
    Center,
    Parent,
    Child(usize),
}

#[derive(Debug, Clone)]
struct PathEntry {
    /// Index in parent's `children`.
    child_index: usize,
    /// Locked center coordinate of the parent level where it was anchored.
    center: Point,
    /// Angle of this node relative to its parent.
    angle_deg: f64,
    /// Actual stroke/click distance from parent.
    trace_length: f64,
}

#[derive(Debug, Clone)]
struct StrokeState {
    start: Point,
    end: Point,
    pause_deadline: Option<Instant>,
}

/// Pure, deterministic interaction state machine supporting both
/// Point-and-Click and Marking-Mode (corner + pause timeout + Turbo modifier).
pub struct MenuSession {
    root: ResolvedMenuNode,
    path: Vec<PathEntry>,
    active_center: Point,
    bounds: (f64, f64),
    pointer_pos: Point,
    click_start_pos: Option<Point>,
    hover: HoverTarget,
    hovered_wedge_range: Option<(f64, f64)>,
    dragged_child: Option<usize>,
    gesture_used: bool,
    stroke: Option<StrokeState>,
    boundaries: WedgeBoundaries,
    gesture_cfg: GestureSettings,
    behavior_cfg: BehaviorSettings,
    theme: Theme,
    revealed: bool,
    reveal_deadline: Option<Instant>,
    hold_modifier: bool,
    hold_rmb: bool,
    closed: bool,
    preview_mode: bool,
}

impl MenuSession {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mut root: ResolvedMenuNode,
        origin: Point,
        bounds: (f64, f64),
        theme: Theme,
        gesture_cfg: GestureSettings,
        behavior_cfg: BehaviorSettings,
        preview_mode: bool,
        now: Instant,
    ) -> Self {
        root.normalize();
        let max_radius = Self::compute_clamp_radius(&theme);
        let center = if preview_mode {
            Point::new(bounds.0 * 0.5, bounds.1 * 0.5)
        } else {
            clamp_to_bounds(origin, bounds.0, bounds.1, max_radius)
        };
        let boundaries = Self::build_boundaries(&root, &[]);
        let (revealed, reveal_deadline) = if preview_mode || behavior_cfg.display_timeout_ms == 0 {
            (true, None)
        } else {
            (
                false,
                Some(now + Duration::from_millis(behavior_cfg.display_timeout_ms)),
            )
        };

        Self {
            root,
            path: Vec::new(),
            active_center: center,
            bounds,
            pointer_pos: center,
            click_start_pos: None,
            hover: HoverTarget::Center,
            hovered_wedge_range: None,
            dragged_child: None,
            gesture_used: false,
            stroke: None,
            boundaries,
            gesture_cfg,
            behavior_cfg,
            theme,
            revealed,
            reveal_deadline,
            hold_modifier: false,
            hold_rmb: false,
            closed: false,
            preview_mode,
        }
    }

    pub fn update_config(
        &mut self,
        mut root: ResolvedMenuNode,
        theme: Theme,
        gesture_cfg: GestureSettings,
        behavior_cfg: BehaviorSettings,
    ) {
        root.normalize();
        self.root = root;
        self.theme = theme;
        self.gesture_cfg = gesture_cfg;
        self.behavior_cfg = behavior_cfg;

        // Validate current path still exists.
        let mut valid_len = 0;
        let mut node = &self.root;
        for entry in &self.path {
            if let Some(next) = node.children.get(entry.child_index) {
                node = next;
                valid_len += 1;
            } else {
                break;
            }
        }
        self.path.truncate(valid_len);
        self.boundaries = Self::build_boundaries(&self.root, &self.path);
        self.hover = HoverTarget::Center;
        self.hovered_wedge_range = None;
        self.dragged_child = None;
    }

    pub fn set_bounds(&mut self, width: f64, height: f64) {
        self.bounds = (width, height);
        if self.preview_mode {
            self.active_center = Point::new(width * 0.5, height * 0.5);
        } else {
            let max_radius = Self::compute_clamp_radius(&self.theme);
            self.active_center = clamp_to_bounds(self.active_center, width, height, max_radius);
        }
    }

    pub fn set_hold_modifier(&mut self, hold: bool) {
        self.hold_modifier = hold;
    }

    pub fn set_hold_rmb(&mut self, hold: bool) {
        self.hold_rmb = hold;
    }

    pub fn relocate_origin(&mut self, origin: Point) {
        let max_radius = Self::compute_clamp_radius(&self.theme);
        self.active_center = clamp_to_bounds(origin, self.bounds.0, self.bounds.1, max_radius);
        self.pointer_pos = self.active_center;
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn is_revealed(&self) -> bool {
        self.revealed
    }

    pub fn root(&self) -> &ResolvedMenuNode {
        &self.root
    }

    pub fn active_node(&self) -> &ResolvedMenuNode {
        let indices: Vec<usize> = self.path.iter().map(|e| e.child_index).collect();
        self.root.at_path(&indices)
    }

    pub fn active_center(&self) -> Point {
        self.active_center
    }

    pub fn pointer_pos(&self) -> Point {
        self.pointer_pos
    }

    pub fn hover(&self) -> HoverTarget {
        self.hover
    }

    pub fn hovered_wedge_range(&self) -> Option<(f64, f64)> {
        self.hovered_wedge_range
    }

    pub fn dragged_child(&self) -> Option<usize> {
        self.dragged_child
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn path_depth(&self) -> usize {
        self.path.len()
    }

    pub fn parent_angle(&self) -> Option<f64> {
        self.path.last().map(|e| normalize_deg(e.angle_deg + 180.0))
    }

    pub fn path_indices(&self) -> Vec<usize> {
        self.path.iter().map(|e| e.child_index).collect()
    }

    /// Returns screen positions for ancestor nodes `[root, ..., active_center]`.
    /// On the live overlay (`!preview_mode`), every ancestor center stays locked
    /// at its exact recorded anchor coordinate.
    pub fn idealized_trace_points(&self) -> Vec<Point> {
        if !self.preview_mode {
            let mut points: Vec<Point> = self.path.iter().map(|e| e.center).collect();
            points.push(self.active_center);
            return points;
        }
        let angles: Vec<f64> = self.path.iter().map(|e| e.angle_deg).collect();
        let lengths: Vec<f64> = self.path.iter().map(|e| e.trace_length).collect();
        let min_len = (self.theme.trace_min_length * self.theme.global_scale) as f64;
        idealize_trace(self.active_center, &angles, &lengths, min_len)
    }

    pub fn preview_mode(&self) -> bool {
        self.preview_mode
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let mut out = self.reveal_deadline;
        if let Some(pause) = self.stroke.as_ref().and_then(|s| s.pause_deadline) {
            out = Some(match out {
                Some(existing) => existing.min(pause),
                None => pause,
            });
        }
        out
    }

    /// Feeds an input event into the state machine and returns emitted commands.
    pub fn handle_event(&mut self, event: InputEvent) -> Vec<SessionCommand> {
        if self.closed {
            return Vec::new();
        }
        let mut cmds = Vec::new();

        match event {
            InputEvent::KeyEscape => {
                self.closed = true;
                self.stroke = None;
                cmds.push(SessionCommand::Cancel);
            }
            InputEvent::Tick { now } => {
                if !self.revealed
                    && let Some(deadline) = self.reveal_deadline
                    && now >= deadline
                {
                    self.revealed = true;
                    self.reveal_deadline = None;
                    cmds.push(SessionCommand::Reveal);
                    cmds.push(SessionCommand::Redraw);
                }

                if let Some(pause_deadline) = self.stroke.as_ref().and_then(|s| s.pause_deadline)
                    && now >= pause_deadline
                {
                    let pos = self.pointer_pos;
                    self.emit_selection(pos, true, &mut cmds);
                }
            }
            InputEvent::ButtonDown {
                button,
                pos,
                mods,
                now: _,
            } => {
                self.pointer_pos = pos;
                self.click_start_pos = Some(pos);
                self.update_hover(pos, &mut cmds);

                if button == MouseButton::Left && mods.is_gesture_active(self.behavior_cfg.hover_mode) {
                    self.stroke = Some(StrokeState {
                        start: pos,
                        end: pos,
                        pause_deadline: None,
                    });
                    if let HoverTarget::Child(idx) = self.hover {
                        self.dragged_child = Some(idx);
                    }
                    cmds.push(SessionCommand::Redraw);
                }
            }
            InputEvent::ButtonUp {
                button,
                pos,
                mods,
                now: _,
            } => {
                self.pointer_pos = pos;
                self.update_hover(pos, &mut cmds);

                let small_drag = if let Some(start) = self.click_start_pos {
                    start.dist(pos) <= self.gesture_cfg.jitter_threshold.max(12.0)
                } else if self.hold_rmb {
                    self.active_center.dist(pos) <= self.gesture_cfg.jitter_threshold.max(12.0)
                } else {
                    true
                };

                if button == MouseButton::Right {
                    if self.hold_rmb {
                        // In desktop RMB long-press mode, releasing RMB executes the
                        // hovered leaf action or cleanly closes the overlay.
                        let prev_hover = self.hover;
                        if matches!(prev_hover, HoverTarget::Child(_)) {
                            let is_drag = !small_drag;
                            if is_drag {
                                self.gesture_used = true;
                            }
                            self.emit_selection(pos, false, &mut cmds);
                        }
                        if !self.closed {
                            self.closed = true;
                            cmds.push(SessionCommand::Cancel);
                        }
                        self.stroke = None;
                        self.dragged_child = None;
                        self.click_start_pos = None;
                        cmds.push(SessionCommand::Redraw);
                        return cmds;
                    }
                    if small_drag {
                        self.closed = true;
                        self.stroke = None;
                        cmds.push(SessionCommand::Cancel);
                        return cmds;
                    }
                }

                if button == MouseButton::Left {
                    // Release commits hovered leaf or performs point-and-click selection.
                    let is_drag_release = self.dragged_child.is_some() && !small_drag;
                    let commit_click = !mods.any_modifier_key()
                        && (self.dragged_child.is_some() || small_drag);
                    let commit_gesture = !self.preview_mode
                        && self.gesture_used
                        && matches!(self.hover, HoverTarget::Child(_));
                    if commit_click || commit_gesture {
                        let mark_via_gesture = is_drag_release || self.gesture_used;
                        if mark_via_gesture {
                            self.gesture_used = true;
                        }
                        self.emit_selection(pos, false, &mut cmds);
                    }
                    self.stroke = None;
                    self.dragged_child = None;
                    self.click_start_pos = None;
                    cmds.push(SessionCommand::Redraw);
                }
            }
            InputEvent::ModifierReleased { pos, mods, now: _ } => {
                self.pointer_pos = pos;
                let can_release = !mods.any_modifier_key()
                    && (self.hold_modifier || !mods.any_gesture_button());
                if can_release {
                    if self.dragged_child.is_some() {
                        let prev_hover = self.hover;
                        self.emit_selection(pos, false, &mut cmds);
                        // In hold-modifier mode (e.g. Alt+Q), releasing Alt on a
                        // submenu that wasn't entered yet closes cleanly instead of
                        // leaving the overlay open.
                        if self.hold_modifier
                            && !self.closed
                            && matches!(prev_hover, HoverTarget::Child(_))
                        {
                            self.closed = true;
                            cmds.push(SessionCommand::Cancel);
                        }
                        self.stroke = None;
                        self.dragged_child = None;
                        cmds.push(SessionCommand::Redraw);
                    } else if self.hold_modifier {
                        self.closed = true;
                        self.stroke = None;
                        cmds.push(SessionCommand::Cancel);
                    }
                }
            }
            InputEvent::PointerMove { pos, mods, now } => {
                self.pointer_pos = pos;

                // Mark-ahead reveal timer resets on movement.
                if !self.revealed && self.behavior_cfg.display_timeout_ms > 0 {
                    self.reveal_deadline =
                        Some(now + Duration::from_millis(self.behavior_cfg.display_timeout_ms));
                }

                let prev_hover = self.hover;
                self.update_hover(pos, &mut cmds);

                let gesture_active = mods.is_gesture_active(self.behavior_cfg.hover_mode);
                if gesture_active {
                    if let HoverTarget::Child(idx) = self.hover {
                        if self.dragged_child != Some(idx) {
                            self.dragged_child = Some(idx);
                        }
                    } else {
                        self.dragged_child = None;
                    }

                    self.process_gesture_move(pos, now, &mut cmds);
                } else {
                    self.stroke = None;
                    self.dragged_child = None;
                }

                if prev_hover != self.hover || self.dragged_child.is_some() {
                    cmds.push(SessionCommand::Redraw);
                }
            }
        }

        cmds
    }

    fn process_gesture_move(
        &mut self,
        pos: Point,
        now: Instant,
        cmds: &mut Vec<SessionCommand>,
    ) {
        let min_stroke = self.gesture_cfg.min_stroke_length * self.theme.global_scale as f64;
        let jitter = self.gesture_cfg.jitter_threshold * self.theme.global_scale as f64;
        let min_angle = self.gesture_cfg.min_stroke_angle;
        let pause_ms = self.gesture_cfg.selection_timeout_ms;

        let Some(stroke) = self.stroke.as_mut() else {
            let init_len = self.active_center.dist(pos);
            let pause_deadline = if init_len > min_stroke && pause_ms > 0 {
                Some(now + Duration::from_millis(pause_ms))
            } else {
                None
            };
            self.stroke = Some(StrokeState {
                start: self.active_center,
                end: pos,
                pause_deadline,
            });
            if init_len > min_stroke && pause_ms == 0 {
                let nsx = pos.x - self.active_center.x;
                let nsy = pos.y - self.active_center.y;
                let scale = min_stroke / init_len;
                let trigger_pt = Point::new(
                    self.active_center.x + nsx * scale,
                    self.active_center.y + nsy * scale,
                );
                self.gesture_used = true;
                self.emit_selection(trigger_pt, true, cmds);
            }
            return;
        };

        let sx = stroke.end.x - stroke.start.x;
        let sy = stroke.end.y - stroke.start.y;
        let stroke_len = (sx * sx + sy * sy).sqrt();

        if stroke_len > min_stroke {
            let tx = pos.x - stroke.end.x;
            let ty = pos.y - stroke.end.y;
            let tip_len = (tx * tx + ty * ty).sqrt();

            if tip_len > jitter {
                stroke.pause_deadline = None;
                let turn_angle = angle_between_deg(sx, sy, tx, ty);
                if turn_angle > min_angle {
                    let corner = stroke.end;
                    self.gesture_used = true;
                    self.emit_selection(corner, true, cmds);
                    return;
                }
                stroke.end = pos;
            }

            if pause_ms == 0 {
                let scale = min_stroke / stroke_len;
                let trigger_pt = Point::new(stroke.start.x + sx * scale, stroke.start.y + sy * scale);
                self.gesture_used = true;
                self.emit_selection(trigger_pt, true, cmds);
            } else if stroke.pause_deadline.is_none() {
                stroke.pause_deadline = Some(now + Duration::from_millis(pause_ms));
            }
        } else {
            stroke.end = pos;
            let new_len = stroke.start.dist(pos);
            if new_len > min_stroke {
                if pause_ms == 0 {
                    let nsx = pos.x - stroke.start.x;
                    let nsy = pos.y - stroke.start.y;
                    let scale = min_stroke / new_len;
                    let trigger_pt = Point::new(stroke.start.x + nsx * scale, stroke.start.y + nsy * scale);
                    self.gesture_used = true;
                    self.emit_selection(trigger_pt, true, cmds);
                } else {
                    stroke.pause_deadline = Some(now + Duration::from_millis(pause_ms));
                }
            }
        }
    }

    fn update_hover(&mut self, pos: Point, cmds: &mut Vec<SessionCommand>) {
        let inner = (self.theme.wedge_inner_radius * self.theme.global_scale) as f64;
        let dx = pos.x - self.active_center.x;
        let dy = pos.y - self.active_center.y;
        let hit = hit_test_wedge(dx, dy, inner, &self.boundaries);

        let (new_hover, new_range) = match hit {
            WedgeHit::Center => (HoverTarget::Center, None),
            WedgeHit::Parent { start_deg, end_deg } => (HoverTarget::Parent, Some((start_deg, end_deg))),
            WedgeHit::Child {
                index,
                start_deg,
                end_deg,
            } => (HoverTarget::Child(index), Some((start_deg, end_deg))),
        };

        if new_hover != self.hover || new_range != self.hovered_wedge_range {
            self.hover = new_hover;
            self.hovered_wedge_range = new_range;
            let child_index = match new_hover {
                HoverTarget::Child(i) => Some(i),
                _ => None,
            };
            cmds.push(SessionCommand::HoverChanged {
                child_index,
                parent_hovered: matches!(new_hover, HoverTarget::Parent),
            });
        }
    }

    fn emit_selection(
        &mut self,
        coords: Point,
        from_gesture: bool,
        cmds: &mut Vec<SessionCommand>,
    ) {
        self.stroke = None;

        match self.hover {
            HoverTarget::Child(idx) => {
                let Some(child) = self.active_node().children.get(idx).cloned() else {
                    return;
                };

                // Ignore gesture-only selection of leaf nodes unless hover mode is active.
                if from_gesture && !self.behavior_cfg.hover_mode && !child.is_submenu() {
                    return;
                }

                self.dragged_child = None;

                if child.is_submenu() {
                    let prev_center = self.active_center;
                    let max_radius = Self::compute_clamp_radius(&self.theme);
                    let next_center = if self.preview_mode {
                        Point::new(self.bounds.0 * 0.5, self.bounds.1 * 0.5)
                    } else {
                        clamp_to_bounds(coords, self.bounds.0, self.bounds.1, max_radius)
                    };
                    let dist = prev_center.dist(next_center);
                    let actual_angle = if !self.preview_mode && dist > 1.0 {
                        angle_deg_from_delta(
                            next_center.x - prev_center.x,
                            next_center.y - prev_center.y,
                        )
                    } else {
                        child.angle
                    };
                    self.path.push(PathEntry {
                        child_index: idx,
                        center: prev_center,
                        angle_deg: actual_angle,
                        trace_length: dist,
                    });
                    self.active_center = next_center;
                    self.boundaries = Self::build_boundaries(&self.root, &self.path);
                    self.hover = HoverTarget::Center;
                    self.hovered_wedge_range = None;

                    tracing::info!(submenu = child.name, from_gesture, "钻入子菜单");
                    if from_gesture {
                        self.gesture_used = true;
                        self.stroke = Some(StrokeState {
                            start: self.active_center,
                            end: self.pointer_pos,
                            pause_deadline: None,
                        });
                        self.update_hover(self.pointer_pos, cmds);
                    }
                    cmds.push(SessionCommand::Redraw);
                } else {
                    // Leaf node: either an action or an empty submenu.
                    if child.item_type.is_submenu_type() {
                        // Empty submenu/dynamic menu: stay open and just notify redraw.
                        cmds.push(SessionCommand::Redraw);
                        return;
                    }
                    let via_gesture = self.gesture_used || from_gesture;
                    if !self.preview_mode {
                        self.closed = true;
                    }
                    cmds.push(SessionCommand::ExecuteAction {
                        id: child.id,
                        name: child.name,
                        item_type: child.item_type,
                        data: child.data,
                        via_gesture,
                    });
                }
            }
            HoverTarget::Parent => {
                if !self.path.is_empty() {
                    self.pop_to_parent(coords, cmds);
                }
            }
            HoverTarget::Center => {
                if from_gesture || !self.path.is_empty() {
                    // Clicking a submenu's own center icon keeps the submenu open;
                    // use the collapsed parent badge/wedge (`HoverTarget::Parent`) to go back.
                    return;
                }
                if !self.preview_mode {
                    self.closed = true;
                    cmds.push(SessionCommand::Cancel);
                }
            }
        }
    }

    fn pop_to_parent(&mut self, coords: Point, cmds: &mut Vec<SessionCommand>) {
        let Some(entry) = self.path.pop() else {
            return;
        };
        self.dragged_child = None;
        self.active_center = if self.preview_mode {
            Point::new(self.bounds.0 * 0.5, self.bounds.1 * 0.5)
        } else {
            let _ = coords;
            entry.center
        };
        self.boundaries = Self::build_boundaries(&self.root, &self.path);
        self.hover = HoverTarget::Center;
        self.hovered_wedge_range = None;
        cmds.push(SessionCommand::Redraw);
    }

    fn build_boundaries(root: &ResolvedMenuNode, path: &[PathEntry]) -> WedgeBoundaries {
        let indices: Vec<usize> = path.iter().map(|e| e.child_index).collect();
        let active = root.at_path(&indices);
        let item_angles: Vec<f64> = active.children.iter().map(|c| c.angle).collect();
        let parent_angle = path.last().map(|e| normalize_deg(e.angle_deg + 180.0));
        compute_separator_angles(&item_angles, parent_angle)
    }

    pub fn compute_clamp_radius(theme: &Theme) -> f64 {
        let child_extent = (theme.child_offset_hover + theme.child_size_hover * 0.5)
            .max(theme.child_offset + theme.child_size * 0.5);
        let grandchild_extent = child_extent + theme.grandchild_offset_hover + theme.grandchild_size_hover * 0.5;
        let r = grandchild_extent
            .max(theme.wedge_inner_radius)
            .max(theme.center_size_hover * 0.5);
        (r * theme.global_scale) as f64 + 12.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tree() -> ResolvedMenuNode {
        ResolvedMenuNode {
            id: String::new(),
            name: "根菜单".into(),
            icon: "◎".into(),
            item_type: ItemType::CustomMenu,
            data: String::new(),
            angle: -1.0,
            show_label: true,
            children: vec![
                ResolvedMenuNode {
                    id: String::new(),
                    name: "工具".into(),
                    icon: "🔧".into(),
                    item_type: ItemType::CustomMenu,
                    data: String::new(),
                    angle: -1.0, // 0° (up)
                    show_label: true,
                    children: vec![ResolvedMenuNode {
                        id: String::new(),
                        name: "终端".into(),
                        icon: ">_".into(),
                        item_type: ItemType::Command,
                        data: "alacritty".into(),
                        angle: 90.0,
                        show_label: true,
                        children: vec![],
                    }],
                },
                ResolvedMenuNode {
                    id: String::new(),
                    name: "锁屏".into(),
                    icon: "🔒".into(),
                    item_type: ItemType::Command,
                    data: "swaylock".into(),
                    angle: -1.0, // 180° (down)
                    show_label: true,
                    children: vec![],
                },
            ],
        }
    }

    fn make_session(now: Instant) -> MenuSession {
        MenuSession::new(
            sample_tree(),
            Point::new(500.0, 500.0),
            (1536.0, 960.0),
            Theme::default(),
            GestureSettings {
                min_stroke_length: 100.0,
                min_stroke_angle: 20.0,
                jitter_threshold: 8.0,
                selection_timeout_ms: 100,
            },
            BehaviorSettings::default(),
            false,
            now,
        )
    }

    #[test]
    fn point_and_click_submenu_and_action() {
        let now = Instant::now();
        let mut s = make_session(now);

        // Move up into "工具" wedge (0°).
        let _ = s.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 380.0),
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.hover(), HoverTarget::Child(0));

        // Click to drill into submenu.
        let _ = s.handle_event(InputEvent::ButtonDown {
            button: MouseButton::Left,
            pos: Point::new(500.0, 380.0),
            mods: Modifiers {
                button_left: true,
                ..Default::default()
            },
            now,
        });
        let _ = s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: Point::new(500.0, 380.0),
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.path_depth(), 1);
        assert_eq!(s.active_node().name, "工具");

        // Move right (90°) into "终端" leaf action.
        let _ = s.handle_event(InputEvent::PointerMove {
            pos: Point::new(620.0, 380.0),
            mods: Modifiers::default(),
            now,
        });
        let _ = s.handle_event(InputEvent::ButtonDown {
            button: MouseButton::Left,
            pos: Point::new(620.0, 380.0),
            mods: Modifiers {
                button_left: true,
                ..Default::default()
            },
            now,
        });
        let cmds = s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: Point::new(620.0, 380.0),
            mods: Modifiers::default(),
            now,
        });
        assert!(s.is_closed());
        assert!(cmds.iter().any(|c| matches!(
            c,
            SessionCommand::ExecuteAction { data, via_gesture: false, .. } if data == "alacritty"
        )));
    }

    #[test]
    fn marking_mode_corner_drills_in_and_release_executes() {
        let now = Instant::now();
        let mut s = make_session(now);
        let drag_mods = Modifiers {
            button_left: true,
            ..Default::default()
        };

        // Press at center.
        s.handle_event(InputEvent::ButtonDown {
            button: MouseButton::Left,
            pos: Point::new(500.0, 500.0),
            mods: drag_mods,
            now,
        });
        // Swipe straight up past min_stroke_length (100px).
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 370.0),
            mods: drag_mods,
            now: now + Duration::from_millis(20),
        });
        assert_eq!(s.path_depth(), 0);
        // Turn sharp right (>20° corner) to trigger submenu drill-down.
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(540.0, 370.0),
            mods: drag_mods,
            now: now + Duration::from_millis(35),
        });
        assert_eq!(s.path_depth(), 1);
        assert_eq!(s.active_node().name, "工具");

        // Continue moving right to hover "终端".
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(630.0, 370.0),
            mods: drag_mods,
            now: now + Duration::from_millis(60),
        });
        assert_eq!(s.hover(), HoverTarget::Child(0));

        // Release mouse button to commit leaf action via gesture!
        let cmds = s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: Point::new(630.0, 370.0),
            mods: Modifiers::default(),
            now: now + Duration::from_millis(80),
        });
        assert!(s.is_closed());
        assert!(cmds.iter().any(|c| matches!(
            c,
            SessionCommand::ExecuteAction { data, via_gesture: true, .. } if data == "alacritty"
        )));
    }

    #[test]
    fn marking_mode_pause_timeout_drills_into_submenu() {
        let now = Instant::now();
        let mut s = make_session(now);
        let drag_mods = Modifiers {
            button_left: true,
            ..Default::default()
        };

        s.handle_event(InputEvent::ButtonDown {
            button: MouseButton::Left,
            pos: Point::new(500.0, 500.0),
            mods: drag_mods,
            now,
        });
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 360.0),
            mods: drag_mods,
            now: now + Duration::from_millis(10),
        });
        assert_eq!(s.path_depth(), 0);
        // Tick after pause timeout (100ms).
        s.handle_event(InputEvent::Tick {
            now: now + Duration::from_millis(120),
        });
        assert_eq!(s.path_depth(), 1);
    }

    #[test]
    fn escape_cancels_and_parent_navigates_back() {
        let now = Instant::now();
        let mut s = make_session(now);
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 380.0),
            mods: Modifiers::default(),
            now,
        });
        s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: Point::new(500.0, 380.0),
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.path_depth(), 1);

        // Move straight down (180°, parent back wedge) and click.
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 500.0),
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.hover(), HoverTarget::Parent);
        s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: Point::new(500.0, 500.0),
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.path_depth(), 0);

        let cmds = s.handle_event(InputEvent::KeyEscape);
        assert!(s.is_closed());
        assert_eq!(cmds, vec![SessionCommand::Cancel]);
    }

    #[test]
    fn clicking_submenu_center_stays_open() {
        let now = Instant::now();
        let mut s = make_session(now);
        // Drill into submenu "工具" at top (0°).
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 380.0),
            mods: Modifiers::default(),
            now,
        });
        s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: Point::new(500.0, 380.0),
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.path_depth(), 1);
        let center = s.active_center();

        // Clicking the submenu's own center badge must NOT pop back to parent.
        s.handle_event(InputEvent::PointerMove {
            pos: center,
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.hover(), HoverTarget::Center);
        s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: center,
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.path_depth(), 1);
        assert!(!s.is_closed());

        // Clicking the parent badge/wedge still navigates back.
        let parent_pos = Point::new(center.x, center.y + 120.0);
        s.handle_event(InputEvent::PointerMove {
            pos: parent_pos,
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.hover(), HoverTarget::Parent);
        s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: parent_pos,
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.path_depth(), 0);
    }

    #[test]
    fn single_swipe_leaf_reports_via_gesture() {
        let now = Instant::now();
        let mut s = make_session(now);
        let drag_mods = Modifiers {
            button_left: true,
            ..Default::default()
        };

        s.handle_event(InputEvent::ButtonDown {
            button: MouseButton::Left,
            pos: Point::new(500.0, 500.0),
            mods: drag_mods,
            now,
        });
        // Swipe straight down (180°) into "锁屏" leaf node and release immediately.
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 650.0),
            mods: drag_mods,
            now: now + Duration::from_millis(20),
        });
        let cmds = s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: Point::new(500.0, 650.0),
            mods: Modifiers::default(),
            now: now + Duration::from_millis(35),
        });
        assert!(s.is_closed());
        assert!(cmds.iter().any(|c| matches!(
            c,
            SessionCommand::ExecuteAction { data, via_gesture: true, .. } if data == "swaylock"
        )));
    }

    #[test]
    fn turbo_modifier_swipe_and_release_executes() {
        let now = Instant::now();
        let mut s = make_session(now);
        let turbo = Modifiers {
            ctrl: true,
            ..Default::default()
        };

        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 360.0),
            mods: turbo,
            now,
        });
        s.handle_event(InputEvent::Tick {
            now: now + Duration::from_millis(120),
        });
        assert_eq!(s.path_depth(), 1);
        s.handle_event(InputEvent::PointerMove {
            pos: Point::new(620.0, 360.0),
            mods: turbo,
            now: now + Duration::from_millis(150),
        });
        let cmds = s.handle_event(InputEvent::ModifierReleased {
            pos: Point::new(620.0, 360.0),
            mods: Modifiers::default(),
            now: now + Duration::from_millis(170),
        });
        assert!(s.is_closed());
        assert!(cmds.iter().any(|c| matches!(
            c,
            SessionCommand::ExecuteAction { data, via_gesture: true, .. } if data == "alacritty"
        )));
    }

    #[test]
    fn hold_modifier_closes_on_release_at_center_or_executes_leaf() {
        let now = Instant::now();
        // 1. Peek at center, release Alt -> cleanly cancels/closes.
        let mut s = make_session(now);
        s.set_hold_modifier(true);
        let cmds = s.handle_event(InputEvent::ModifierReleased {
            pos: Point::new(500.0, 500.0),
            mods: Modifiers::default(),
            now,
        });
        assert!(s.is_closed());
        assert_eq!(cmds, vec![SessionCommand::Cancel]);

        // 2. Hold Alt, move to leaf "锁屏" (180°), release Alt -> executes & closes.
        let mut s2 = make_session(now);
        s2.set_hold_modifier(true);
        s2.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 620.0),
            mods: Modifiers {
                alt: true,
                ..Default::default()
            },
            now,
        });
        let cmds2 = s2.handle_event(InputEvent::ModifierReleased {
            pos: Point::new(500.0, 620.0),
            mods: Modifiers::default(),
            now,
        });
        assert!(s2.is_closed());
        assert!(cmds2.iter().any(|c| matches!(
            c,
            SessionCommand::ExecuteAction { data, .. } if data == "swaylock"
        )));
    }

    #[test]
    fn hold_rmb_executes_leaf_or_cancels_on_release() {
        let now = Instant::now();
        let mut s = make_session(now);
        s.set_hold_rmb(true);
        let rmb = Modifiers {
            button_right: true,
            ..Default::default()
        };
        // Release without leaving center -> cancel.
        let cancel_cmds = s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Right,
            pos: Point::new(500.0, 500.0),
            mods: Modifiers::default(),
            now,
        });
        assert!(s.is_closed());
        assert!(cancel_cmds.contains(&SessionCommand::Cancel));

        // Drag straight down to leaf "锁屏" while holding RMB, release RMB -> executes!
        let mut s2 = make_session(now);
        s2.set_hold_rmb(true);
        s2.handle_event(InputEvent::PointerMove {
            pos: Point::new(500.0, 640.0),
            mods: rmb,
            now: now + Duration::from_millis(20),
        });
        let exec_cmds = s2.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Right,
            pos: Point::new(500.0, 640.0),
            mods: Modifiers::default(),
            now: now + Duration::from_millis(60),
        });
        assert!(s2.is_closed());
        assert!(exec_cmds.iter().any(|c| matches!(
            c,
            SessionCommand::ExecuteAction { data, via_gesture: true, .. } if data == "swaylock"
        )));
    }

    #[test]
    fn centers_stay_locked_across_submenu_drill_and_return() {
        let now = Instant::now();
        let mut s = make_session(now);
        let root_pos = s.active_center();
        assert_eq!(root_pos, Point::new(500.0, 500.0));

        // Click the top submenu ("常用工具" at 0°) at an off-axis point.
        let drill_pos = Point::new(540.0, 260.0);
        s.handle_event(InputEvent::PointerMove {
            pos: drill_pos,
            mods: Modifiers::default(),
            now,
        });
        s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: drill_pos,
            mods: Modifiers::default(),
            now,
        });

        // Root center must stay permanently locked at root_pos, active at drill_pos.
        assert_eq!(s.path_depth(), 1);
        assert_eq!(s.active_center(), drill_pos);
        let trace = s.idealized_trace_points();
        assert_eq!(trace.len(), 2);
        assert_eq!(trace[0], root_pos);
        assert_eq!(trace[1], drill_pos);

        // Clicking the submenu's own center stays in the submenu.
        s.handle_event(InputEvent::PointerMove {
            pos: drill_pos,
            mods: Modifiers::default(),
            now,
        });
        s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: drill_pos,
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.path_depth(), 1);
        assert_eq!(s.active_center(), drill_pos);

        // Return to parent by clicking the collapsed parent badge at root_pos: must restore exact root_pos.
        s.handle_event(InputEvent::PointerMove {
            pos: root_pos,
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.hover(), HoverTarget::Parent);
        s.handle_event(InputEvent::ButtonUp {
            button: MouseButton::Left,
            pos: root_pos,
            mods: Modifiers::default(),
            now,
        });
        assert_eq!(s.path_depth(), 0);
        assert_eq!(s.active_center(), root_pos);
    }
}
