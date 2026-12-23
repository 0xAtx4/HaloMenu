use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn dist(self, other: Self) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }
}

/// Normalizes an angle to `[0.0, 360.0)`.
pub fn normalize_deg(angle: f64) -> f64 {
    angle.rem_euclid(360.0)
}

/// Computes clockwise angle in degrees where 0° is straight up (negative Y),
/// 90° is right (positive X), 180° is down (positive Y), 270° is left.
pub fn angle_deg_from_delta(dx: f64, dy: f64) -> f64 {
    let rad = dx.atan2(-dy);
    normalize_deg(rad * 180.0 / PI)
}

/// Converts a clockwise angle (0° = up) and radius to `(dx, dy)` screen offset.
pub fn deg_to_offset(angle_deg: f64, radius: f64) -> Point {
    let rad = angle_deg * PI / 180.0;
    Point::new(rad.sin() * radius, -rad.cos() * radius)
}

/// Angle in degrees between two 2D vectors (`0..=180`).
pub fn angle_between_deg(ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let len_a = (ax * ax + ay * ay).sqrt();
    let len_b = (bx * bx + by * by).sqrt();
    if len_a < 1e-9 || len_b < 1e-9 {
        return 0.0;
    }
    let dot = ((ax * bx + ay * by) / (len_a * len_b)).clamp(-1.0, 1.0);
    dot.acos() * 180.0 / PI
}

/// Computes deterministic clockwise angles in `[0, 360)` for menu items.
///
/// Items with `fixed_angle >= 0` stay anchored at their normalized angle
/// (if monotonically ordered around the circle; conflicting out-of-order fixed
/// angles are safely treated as auto-placed rather than silently dropped).
/// Unfixed items are evenly interpolated across each gap. When `parent_angle`
/// is provided (for submenus), angular space is reserved for the back wedge.
pub fn compute_item_angles(fixed_angles_opt: &[f64], parent_angle: Option<f64>) -> Vec<f64> {
    let n = fixed_angles_opt.len();
    if n == 0 {
        return Vec::new();
    }

    let parent = parent_angle.map(normalize_deg);

    // Collect valid fixed angles that strictly increase in index order.
    let mut fixed: Vec<(usize, f64)> = Vec::new();
    for (idx, &raw) in fixed_angles_opt.iter().enumerate() {
        if raw >= 0.0 && raw.is_finite() {
            let mut a = normalize_deg(raw);
            if let Some(pa) = parent
                && angular_diff(a, pa) < 0.5
            {
                a = normalize_deg(a + 1.0);
            }
            if fixed.last().is_none_or(|&(_, prev)| a > prev + 0.01) {
                fixed.push((idx, a));
            }
        }
    }

    let mut result = vec![0.0; n];

    // If no fixed angle was provided, pick the first angle to anchor at 0°
    // (or the evenly spaced slot closest to 0° when avoiding `parent_angle`).
    if fixed.is_empty() {
        let first_angle = if let Some(pa) = parent {
            let step = 360.0 / (n + 1) as f64;
            let mut best = normalize_deg(pa + step);
            let mut best_diff = angular_diff(best, 0.0);
            for i in 1..=n {
                let candidate = normalize_deg(pa + step * i as f64);
                let diff = angular_diff(candidate, 0.0);
                if diff < best_diff {
                    best_diff = diff;
                    best = candidate;
                }
            }
            best
        } else {
            0.0
        };
        fixed.push((0, first_angle));
    }

    let f_len = fixed.len();
    for i in 0..f_len {
        let (begin_idx, begin_angle) = fixed[i];
        let (end_idx, mut end_angle) = fixed[(i + 1) % f_len];
        result[begin_idx] = begin_angle;

        if end_angle <= begin_angle {
            end_angle += 360.0;
        }

        let mut wedge_item_count = (end_idx + n - begin_idx - 1) % n;
        let mut parent_in_wedge = false;
        let mut parent_shifted = 0.0;

        if let Some(mut pa) = parent {
            if pa < begin_angle {
                pa += 360.0;
            }
            if pa > begin_angle && pa < end_angle {
                parent_in_wedge = true;
                parent_shifted = pa;
                wedge_item_count += 1;
            }
        }

        let gap = (end_angle - begin_angle) / (wedge_item_count + 1) as f64;
        let mut idx = (begin_idx + 1) % n;
        let mut step = 1usize;
        let mut parent_gap_pending = parent_in_wedge;

        while idx != end_idx {
            let mut angle = begin_angle + gap * step as f64;
            if parent_gap_pending && angle + gap * 0.5 > parent_shifted {
                step += 1;
                angle = begin_angle + gap * step as f64;
                parent_gap_pending = false;
            }
            result[idx] = normalize_deg(angle);
            idx = (idx + 1) % n;
            step += 1;
        }
    }

    result
}

pub fn angular_diff(a: f64, b: f64) -> f64 {
    let d = (normalize_deg(a) - normalize_deg(b)).abs();
    d.min(360.0 - d)
}

#[derive(Debug, Clone, PartialEq)]
pub struct WedgeBoundaries {
    /// Sorted-ring list of all angles including optional parent angle.
    pub ring_angles: Vec<f64>,
    /// Boundary (separator) angles positioned midway between adjacent ring angles.
    /// `separators[i]` is the start boundary of ring entry `i`.
    pub separators: Vec<f64>,
    /// Which index in `ring_angles` corresponds to the parent back link, if any.
    pub parent_ring_index: Option<usize>,
    /// Maps ring index -> original child index (None if parent link).
    pub ring_to_child: Vec<Option<usize>>,
}

/// Builds wedge separator boundaries for `item_angles` plus optional `parent_angle`.
pub fn compute_separator_angles(item_angles: &[f64], parent_angle: Option<f64>) -> WedgeBoundaries {
    let mut entries: Vec<(f64, Option<usize>)> = item_angles
        .iter()
        .enumerate()
        .map(|(i, &a)| (normalize_deg(a), Some(i)))
        .collect();

    if let Some(pa) = parent_angle {
        entries.push((normalize_deg(pa), None));
    }

    entries.sort_by(|a, b| a.0.total_cmp(&b.0));

    let ring_angles: Vec<f64> = entries.iter().map(|e| e.0).collect();
    let ring_to_child: Vec<Option<usize>> = entries.iter().map(|e| e.1).collect();
    let parent_ring_index = ring_to_child.iter().position(Option::is_none);

    let len = ring_angles.len();
    let mut separators = Vec::with_capacity(len);
    if len >= 2 {
        for i in 0..len {
            let prev = ring_angles[(i + len - 1) % len];
            let mut curr = ring_angles[i];
            if curr < prev {
                curr += 360.0;
            }
            separators.push(normalize_deg((prev + curr) * 0.5));
        }
    }

    WedgeBoundaries {
        ring_angles,
        separators,
        parent_ring_index,
        ring_to_child,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WedgeHit {
    Center,
    Parent { start_deg: f64, end_deg: f64 },
    Child {
        index: usize,
        start_deg: f64,
        end_deg: f64,
    },
}

/// Hit-tests a pointer offset `(dx, dy)` relative to the active menu center.
pub fn hit_test_wedge(
    dx: f64,
    dy: f64,
    inner_radius: f64,
    boundaries: &WedgeBoundaries,
) -> WedgeHit {
    let dist = (dx * dx + dy * dy).sqrt();
    if dist <= inner_radius || boundaries.ring_angles.is_empty() {
        return WedgeHit::Center;
    }

    let len = boundaries.ring_angles.len();
    if len == 1 {
        return match boundaries.ring_to_child[0] {
            Some(index) => WedgeHit::Child {
                index,
                start_deg: 0.0,
                end_deg: 360.0,
            },
            None => WedgeHit::Parent {
                start_deg: 0.0,
                end_deg: 360.0,
            },
        };
    }

    let angle = angle_deg_from_delta(dx, dy);
    for i in 0..len {
        let start = boundaries.separators[i];
        let mut end = boundaries.separators[(i + 1) % len];
        if end < start {
            end += 360.0;
        }
        let in_wedge =
            (angle >= start && angle < end) || (angle + 360.0 >= start && angle + 360.0 < end);
        if in_wedge {
            return match boundaries.ring_to_child[i] {
                Some(index) => WedgeHit::Child {
                    index,
                    start_deg: start,
                    end_deg: end,
                },
                None => WedgeHit::Parent {
                    start_deg: start,
                    end_deg: end,
                },
            };
        }
    }

    WedgeHit::Center
}

/// Clamps menu center coordinates so the entire ring fits inside `[0..w, 0..h]`.
pub fn clamp_to_bounds(p: Point, bounds_w: f64, bounds_h: f64, margin_radius: f64) -> Point {
    let min_x = margin_radius.min(bounds_w * 0.5);
    let max_x = (bounds_w - margin_radius).max(bounds_w * 0.5);
    let min_y = margin_radius.min(bounds_h * 0.5);
    let max_y = (bounds_h - margin_radius).max(bounds_h * 0.5);
    Point::new(p.x.clamp(min_x, max_x).floor(), p.y.clamp(min_y, max_y).floor())
}

/// Computes idealized screen positions for every node in the active path
/// (from root `[0]` to current tip `[last]`) so segments follow exact ideal angles.
pub fn idealize_trace(
    tip: Point,
    segment_angles_deg: &[f64],
    actual_lengths: &[f64],
    min_trace_length: f64,
) -> Vec<Point> {
    let k = segment_angles_deg.len();
    let mut positions = vec![tip; k + 1];
    for i in (0..k).rev() {
        let len = actual_lengths.get(i).copied().unwrap_or(0.0).max(min_trace_length);
        let offset = deg_to_offset(segment_angles_deg[i], len);
        positions[i] = Point::new(positions[i + 1].x - offset.x, positions[i + 1].y - offset.y);
    }
    positions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polar_direction_matches_flypie() {
        assert!((angle_deg_from_delta(0.0, -10.0) - 0.0).abs() < 1e-6);
        assert!((angle_deg_from_delta(10.0, 0.0) - 90.0).abs() < 1e-6);
        assert!((angle_deg_from_delta(0.0, 10.0) - 180.0).abs() < 1e-6);
        assert!((angle_deg_from_delta(-10.0, 0.0) - 270.0).abs() < 1e-6);

        let p = deg_to_offset(90.0, 100.0);
        assert!((p.x - 100.0).abs() < 1e-6);
        assert!(p.y.abs() < 1e-6);
    }

    #[test]
    fn even_distribution_four_items() {
        let angles = compute_item_angles(&[-1.0, -1.0, -1.0, -1.0], None);
        assert_eq!(angles.len(), 4);
        assert!((angles[0] - 0.0).abs() < 1e-5);
        assert!((angles[1] - 90.0).abs() < 1e-5);
        assert!((angles[2] - 180.0).abs() < 1e-5);
        assert!((angles[3] - 270.0).abs() < 1e-5);
    }

    #[test]
    fn fixed_angles_anchor_neighbors() {
        let angles = compute_item_angles(&[-1.0, 90.0, -1.0, 270.0], None);
        assert!((angles[1] - 90.0).abs() < 1e-5);
        assert!((angles[3] - 270.0).abs() < 1e-5);
        assert!((angles[2] - 180.0).abs() < 1e-5);
        assert!((angles[0] - 0.0).abs() < 1e-5);
    }

    #[test]
    fn parent_angle_reserves_gap() {
        let angles = compute_item_angles(&[-1.0, -1.0, -1.0], Some(180.0));
        for a in &angles {
            assert!(angular_diff(*a, 180.0) > 30.0, "item too close to parent angle: {a}");
        }
    }

    #[test]
    fn wedge_hit_test_center_child_parent() {
        let item_angles = vec![0.0, 90.0, 270.0];
        let b = compute_separator_angles(&item_angles, Some(180.0));
        assert_eq!(hit_test_wedge(0.0, 0.0, 50.0, &b), WedgeHit::Center);
        assert!(matches!(
            hit_test_wedge(0.0, -100.0, 50.0, &b),
            WedgeHit::Child { index: 0, .. }
        ));
        assert!(matches!(
            hit_test_wedge(100.0, 0.0, 50.0, &b),
            WedgeHit::Child { index: 1, .. }
        ));
        assert!(matches!(
            hit_test_wedge(0.0, 100.0, 50.0, &b),
            WedgeHit::Parent { .. }
        ));
        assert!(matches!(
            hit_test_wedge(-100.0, 0.0, 50.0, &b),
            WedgeHit::Child { index: 2, .. }
        ));
    }

    #[test]
    fn idealize_trace_preserves_tip_and_angle() {
        let tip = Point::new(500.0, 400.0);
        let pos = idealize_trace(tip, &[90.0], &[120.0], 200.0);
        assert_eq!(pos.len(), 2);
        assert!((pos[1].x - 500.0).abs() < 1e-6);
        assert!((pos[1].y - 400.0).abs() < 1e-6);
        assert!((pos[0].x - 300.0).abs() < 1e-6);
        assert!((pos[0].y - 400.0).abs() < 1e-6);
    }

    #[test]
    fn clamp_keeps_inside_viewport() {
        let p = clamp_to_bounds(Point::new(10.0, 10.0), 1000.0, 800.0, 150.0);
        assert_eq!(p, Point::new(150.0, 150.0));
        let p2 = clamp_to_bounds(Point::new(990.0, 790.0), 1000.0, 800.0, 150.0);
        assert_eq!(p2, Point::new(850.0, 650.0));
    }
}
