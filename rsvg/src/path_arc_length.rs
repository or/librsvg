//! Arc-length parameterization of SVG paths.
//!
//! This module builds a lookup table from a [`Path`] that allows querying:
//! given a distance `s` along the path, what is the `(x, y)` position and
//! tangent angle?  This is the geometric primitive needed by `<textPath>`.
//!
//! ## Algorithm
//!
//! We walk each segment of the path and numerically integrate its arc length
//! using 5-point Gaussian-Legendre quadrature (accurate to ~8 significant
//! figures for smooth curves).  The result is a cumulative table of
//! `(segment_end_arc_length, SegmentEntry)` entries; queries binary-search
//! this table and then solve within the matched segment.
//!
//! Supported segment types:
//! - `LineTo` — exact analytic length and linear interpolation.
//! - `CurveTo` (cubic Bézier) — numerical arc length + parameter inversion
//!   via bisection.
//! - `Arc` (elliptical arc) — converted to a cubic Bézier approximation first
//!   (using the same method as the rest of librsvg), then treated as `CurveTo`.
//! - `MoveTo` / `ClosePath` — reset or close the current subpath.

use std::f64::consts::PI;

use crate::path_builder::{arc_segment, CubicBezierCurve, EllipticalArc, Path, PathCommand};

// ---------------------------------------------------------------------------
// Gauss-Legendre quadrature nodes and weights (n = 5) on [-1, 1]
// ---------------------------------------------------------------------------
// Nodes: ±0.90618, ±0.53847, 0
// Weights: 0.23693, 0.47863, 0.56889
const GL5_T: [f64; 5] = [
    -0.906_179_845_938_664,
    -0.538_469_310_105_683,
    0.0,
    0.538_469_310_105_683,
    0.906_179_845_938_664,
];
const GL5_W: [f64; 5] = [
    0.236_926_885_056_189,
    0.478_628_670_499_366,
    0.568_888_888_888_889,
    0.478_628_670_499_366,
    0.236_926_885_056_189,
];

// ---------------------------------------------------------------------------
// Cubic Bézier helpers
// ---------------------------------------------------------------------------

/// Evaluates a cubic Bézier at parameter `t` ∈ [0, 1].
fn cubic_eval(c: &CubicBezierCurve, from: (f64, f64), t: f64) -> (f64, f64) {
    let (x0, y0) = from;
    let (x1, y1) = c.pt1;
    let (x2, y2) = c.pt2;
    let (x3, y3) = c.to;

    let u = 1.0 - t;
    let x = u * u * u * x0 + 3.0 * u * u * t * x1 + 3.0 * u * t * t * x2 + t * t * t * x3;
    let y = u * u * u * y0 + 3.0 * u * u * t * y1 + 3.0 * u * t * t * y2 + t * t * t * y3;
    (x, y)
}

/// Evaluates the first derivative of a cubic Bézier at parameter `t`.
fn cubic_deriv(c: &CubicBezierCurve, from: (f64, f64), t: f64) -> (f64, f64) {
    let (x0, y0) = from;
    let (x1, y1) = c.pt1;
    let (x2, y2) = c.pt2;
    let (x3, y3) = c.to;

    let u = 1.0 - t;
    let dx = 3.0 * (u * u * (x1 - x0) + 2.0 * u * t * (x2 - x1) + t * t * (x3 - x2));
    let dy = 3.0 * (u * u * (y1 - y0) + 2.0 * u * t * (y2 - y1) + t * t * (y3 - y2));
    (dx, dy)
}

/// Computes the speed |B'(t)| at parameter `t` for a cubic Bézier.
fn cubic_speed(c: &CubicBezierCurve, from: (f64, f64), t: f64) -> f64 {
    let (dx, dy) = cubic_deriv(c, from, t);
    dx.hypot(dy)
}

/// Numerically integrates the arc length of a cubic Bézier from `t=0` to `t=1`
/// using 5-point Gauss-Legendre quadrature.
fn cubic_arc_length(c: &CubicBezierCurve, from: (f64, f64)) -> f64 {
    // Transform from [-1,1] to [0,1]: t = (u+1)/2, dt = du/2
    let half = 0.5_f64;
    let mut sum = 0.0;
    for i in 0..5 {
        let t = half * (GL5_T[i] + 1.0);
        sum += GL5_W[i] * cubic_speed(c, from, t);
    }
    half * sum
}

/// Finds the parameter `t` on a cubic Bézier such that the arc length from
/// `t=0` to `t` equals `target_len`.  Uses bisection.
///
/// Returns `t` in `[0, 1]`.
fn cubic_inv_arc_length(
    c: &CubicBezierCurve,
    from: (f64, f64),
    total_len: f64,
    target_len: f64,
) -> f64 {
    if target_len <= 0.0 {
        return 0.0;
    }
    if target_len >= total_len {
        return 1.0;
    }

    // Bisect: find t such that arc_len(0..t) == target_len.
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;

    for _ in 0..48 {
        let mid = 0.5 * (lo + hi);
        // arc length from 0 to mid = integrate speed over [0, mid]
        let half = mid * 0.5;
        let mut sum = 0.0;
        for i in 0..5 {
            let t = half * (GL5_T[i] + 1.0);
            sum += GL5_W[i] * cubic_speed(c, from, t);
        }
        let len_at_mid = half * sum;

        if len_at_mid < target_len {
            lo = mid;
        } else {
            hi = mid;
        }

        if hi - lo < 1e-10 {
            break;
        }
    }
    0.5 * (lo + hi)
}

// ---------------------------------------------------------------------------
// Segment table entry
// ---------------------------------------------------------------------------

/// One entry in the arc-length table.
enum Segment {
    /// A line from `from` to `to`.
    Line {
        from: (f64, f64),
        to: (f64, f64),
        length: f64,
    },
    /// A cubic Bézier.
    Cubic {
        from: (f64, f64),
        curve: CubicBezierCurve,
        length: f64,
    },
}

impl Segment {
    #[allow(dead_code)]
    fn length(&self) -> f64 {
        match self {
            Segment::Line { length, .. } => *length,
            Segment::Cubic { length, .. } => *length,
        }
    }

    /// Returns the `(x, y, angle_radians)` at the given arc-length offset within this segment.
    ///
    /// `offset` must be in `[0, self.length()]`.
    fn point_and_angle_at(&self, offset: f64) -> (f64, f64, f64) {
        match self {
            Segment::Line { from, to, length } => {
                let t = if *length > 0.0 {
                    (offset / length).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let x = from.0 + t * (to.0 - from.0);
                let y = from.1 + t * (to.1 - from.1);
                let angle = (to.1 - from.1).atan2(to.0 - from.0);
                (x, y, angle)
            }

            Segment::Cubic {
                from,
                curve,
                length,
            } => {
                let t = cubic_inv_arc_length(curve, *from, *length, offset);
                let (x, y) = cubic_eval(curve, *from, t);
                let (dx, dy) = cubic_deriv(curve, *from, t);
                let angle = dy.atan2(dx);
                (x, y, angle)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Arc-length parameterizer for an SVG [`Path`].
///
/// Build one with [`ArcLengthParameterizer::from_path`], then call
/// [`point_and_angle_at`][`ArcLengthParameterizer::point_and_angle_at`] to
/// query positions along the path.
pub struct ArcLengthParameterizer {
    /// Cumulative arc length at the *end* of each segment.
    cumulative: Vec<f64>,
    /// The segments themselves.
    segments: Vec<Segment>,
    /// Total path length.
    total_length: f64,
}

impl ArcLengthParameterizer {
    /// Builds the parameterizer from the given path.
    ///
    /// Only `MoveTo`, `LineTo`, `CurveTo`, `Arc`, and `ClosePath` commands are
    /// processed.  Multiple subpaths are handled: after a `ClosePath`, the
    /// cursor returns to the last `MoveTo` point for a closing line segment,
    /// then subsequent commands continue from there.
    pub fn from_path(path: &Path) -> Self {
        let mut segments: Vec<Segment> = Vec::new();
        let mut cumulative: Vec<f64> = Vec::new();

        let mut cur_x = 0.0_f64;
        let mut cur_y = 0.0_f64;
        let mut move_x = 0.0_f64;
        let mut move_y = 0.0_f64;
        let mut running_length = 0.0_f64;

        for cmd in path.iter() {
            match cmd {
                PathCommand::MoveTo(x, y) => {
                    cur_x = x;
                    cur_y = y;
                    move_x = x;
                    move_y = y;
                }

                PathCommand::LineTo(x, y) => {
                    let from = (cur_x, cur_y);
                    let to = (x, y);
                    let dx = x - cur_x;
                    let dy = y - cur_y;
                    let length = dx.hypot(dy);

                    running_length += length;
                    cumulative.push(running_length);
                    segments.push(Segment::Line { from, to, length });

                    cur_x = x;
                    cur_y = y;
                }

                PathCommand::CurveTo(curve) => {
                    let from = (cur_x, cur_y);
                    let length = cubic_arc_length(&curve, from);

                    running_length += length;
                    cumulative.push(running_length);
                    segments.push(Segment::Cubic {
                        from,
                        curve: curve.clone(),
                        length,
                    });

                    cur_x = curve.to.0;
                    cur_y = curve.to.1;
                }

                PathCommand::Arc(arc) => {
                    // Convert elliptical arc to one or more cubic Bézier approximations.
                    // Use the same split-into-quarters strategy as Cairo.
                    let from = (cur_x, cur_y);
                    let to = arc.to;

                    // Handle degenerate cases: if radius is ~0 or start==end, treat as a line.
                    if (arc.r.0).abs() < 1e-10
                        || (arc.r.1).abs() < 1e-10
                        || (arc.from.0 - arc.to.0).abs() < 1e-10
                            && (arc.from.1 - arc.to.1).abs() < 1e-10
                    {
                        let length = (to.0 - from.0).hypot(to.1 - from.1);
                        running_length += length;
                        cumulative.push(running_length);
                        segments.push(Segment::Line { from, to, length });
                        cur_x = to.0;
                        cur_y = to.1;
                        continue;
                    }

                    // Decompose the elliptical arc into cubic Bézier segments.
                    // We split the angular range into steps of at most π/2.
                    let arc_segs = arc_to_cubics(&arc);
                    let mut seg_from = from;

                    for cubic in arc_segs {
                        let length = cubic_arc_length(&cubic, seg_from);
                        running_length += length;
                        cumulative.push(running_length);
                        let next = cubic.to;
                        segments.push(Segment::Cubic {
                            from: seg_from,
                            curve: cubic,
                            length,
                        });
                        seg_from = next;
                    }

                    cur_x = to.0;
                    cur_y = to.1;
                }

                PathCommand::ClosePath => {
                    // Draw a line back to the most recent MoveTo point.
                    let from = (cur_x, cur_y);
                    let to = (move_x, move_y);
                    let dx = to.0 - from.0;
                    let dy = to.1 - from.1;
                    let length = dx.hypot(dy);

                    if length > 1e-10 {
                        running_length += length;
                        cumulative.push(running_length);
                        segments.push(Segment::Line { from, to, length });
                    }

                    cur_x = move_x;
                    cur_y = move_y;
                }
            }
        }

        ArcLengthParameterizer {
            total_length: running_length,
            cumulative,
            segments,
        }
    }

    /// Total length of the path.
    pub fn total_length(&self) -> f64 {
        self.total_length
    }

    /// Returns `(x, y, angle_in_radians)` at arc-length `s` along the path.
    ///
    /// Returns `None` if `s` is negative or exceeds the total path length, or
    /// if the path has no drawable segments (is empty).
    pub fn point_and_angle_at(&self, s: f64) -> Option<(f64, f64, f64)> {
        if self.segments.is_empty() || s < 0.0 || s > self.total_length + 1e-10 {
            return None;
        }

        let s = s.clamp(0.0, self.total_length);

        // Binary search for the segment whose cumulative range contains `s`.
        let idx = match self
            .cumulative
            .binary_search_by(|cum| cum.partial_cmp(&s).unwrap())
        {
            Ok(i) => i,
            Err(i) => i.min(self.segments.len() - 1),
        };

        let seg_start = if idx == 0 {
            0.0
        } else {
            self.cumulative[idx - 1]
        };

        let offset_within = (s - seg_start).max(0.0);
        Some(self.segments[idx].point_and_angle_at(offset_within))
    }
}

// ---------------------------------------------------------------------------
// Elliptical arc → cubic Bézier decomposition
// ---------------------------------------------------------------------------

/// Decomposes an [`EllipticalArc`] into a sequence of cubic Bézier curves.
///
/// Uses the same angular-subdivision strategy as Cairo: splits the arc into
/// segments of at most π/2 radians, then applies the standard formula from
/// the SVG spec implementation notes.
fn arc_to_cubics(arc: &EllipticalArc) -> Vec<CubicBezierCurve> {
    use crate::path_builder::ArcParameterization;

    match arc.center_parameterization() {
        ArcParameterization::CenterParameters {
            center,
            radii,
            theta1,
            delta_theta,
        } => {
            // Split into at most π/2 steps.
            let n_segs = (delta_theta.abs() / (PI / 2.0)).ceil().max(1.0) as usize;
            let d_theta = delta_theta / n_segs as f64;

            let mut curves = Vec::with_capacity(n_segs);
            let mut th0 = theta1;
            for _ in 0..n_segs {
                let th1 = th0 + d_theta;
                curves.push(arc_segment(center, radii, arc.x_axis_rotation, th0, th1));
                th0 = th1;
            }
            curves
        }

        ArcParameterization::LineTo => {
            // Degenerate: treat as a straight line expressed as a cubic.
            let from = arc.from;
            let to = arc.to;
            let dx = (to.0 - from.0) / 3.0;
            let dy = (to.1 - from.1) / 3.0;
            vec![CubicBezierCurve {
                pt1: (from.0 + dx, from.1 + dy),
                pt2: (from.0 + 2.0 * dx, from.1 + 2.0 * dy),
                to,
            }]
        }

        ArcParameterization::Omit => vec![],
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path_builder::PathBuilder;

    const EPSILON: f64 = 1e-6;

    /// Helper: build an `ArcLengthParameterizer` from a path string.
    fn param_from_str(s: &str) -> ArcLengthParameterizer {
        let mut b = PathBuilder::default();
        b.parse(s).unwrap();
        ArcLengthParameterizer::from_path(&b.into_path())
    }

    #[test]
    fn empty_path_has_zero_length() {
        let p = param_from_str("");
        assert_eq!(p.total_length(), 0.0);
        assert!(p.point_and_angle_at(0.0).is_none());
    }

    #[test]
    fn horizontal_line_length() {
        // M 0 0 L 100 0
        let p = param_from_str("M 0 0 L 100 0");
        assert!((p.total_length() - 100.0).abs() < EPSILON);
    }

    #[test]
    fn horizontal_line_midpoint() {
        let p = param_from_str("M 0 0 L 100 0");
        let (x, y, angle) = p.point_and_angle_at(50.0).unwrap();
        assert!((x - 50.0).abs() < EPSILON);
        assert!((y - 0.0).abs() < EPSILON);
        assert!((angle - 0.0).abs() < EPSILON); // pointing right
    }

    #[test]
    fn diagonal_line_length() {
        // M 0 0 L 3 4  → length = 5
        let p = param_from_str("M 0 0 L 3 4");
        assert!((p.total_length() - 5.0).abs() < EPSILON);
    }

    #[test]
    fn diagonal_line_angle() {
        let p = param_from_str("M 0 0 L 1 1");
        let (_, _, angle) = p.point_and_angle_at(0.0).unwrap();
        // 45 degrees = π/4
        assert!((angle - std::f64::consts::FRAC_PI_4).abs() < EPSILON);
    }

    #[test]
    fn start_and_end_of_line() {
        let p = param_from_str("M 10 20 L 110 20");
        let (x0, y0, _) = p.point_and_angle_at(0.0).unwrap();
        assert!((x0 - 10.0).abs() < EPSILON);
        assert!((y0 - 20.0).abs() < EPSILON);

        let (x1, y1, _) = p.point_and_angle_at(100.0).unwrap();
        assert!((x1 - 110.0).abs() < EPSILON);
        assert!((y1 - 20.0).abs() < EPSILON);
    }

    #[test]
    fn two_segments_cumulative() {
        // M 0 0 L 100 0 L 100 100  → two segments of length 100 each
        let p = param_from_str("M 0 0 L 100 0 L 100 100");
        assert!((p.total_length() - 200.0).abs() < EPSILON);

        // At s=100 we should be at the corner (100, 0)
        let (x, y, _) = p.point_and_angle_at(100.0).unwrap();
        assert!((x - 100.0).abs() < EPSILON);
        assert!((y - 0.0).abs() < EPSILON);

        // At s=150 we should be halfway down the second segment
        let (x, y, _) = p.point_and_angle_at(150.0).unwrap();
        assert!((x - 100.0).abs() < EPSILON);
        assert!((y - 50.0).abs() < EPSILON);
    }

    #[test]
    fn out_of_range_returns_none() {
        let p = param_from_str("M 0 0 L 100 0");
        assert!(p.point_and_angle_at(-1.0).is_none());
        assert!(p.point_and_angle_at(101.0).is_none());
    }

    #[test]
    fn cubic_bezier_straight_line_length() {
        // A cubic that is geometrically a straight line: C 33.3 0 66.6 0 100 0
        let p = param_from_str("M 0 0 C 33.333 0 66.666 0 100 0");
        // Length should be very close to 100 for a straight-line cubic.
        assert!((p.total_length() - 100.0).abs() < 0.01);
    }

    #[test]
    fn cubic_bezier_midpoint_on_straight() {
        let p = param_from_str("M 0 0 C 33.333 0 66.666 0 100 0");
        let (x, _y, _angle) = p.point_and_angle_at(50.0).unwrap();
        // midpoint of a straight cubic is at x≈50
        assert!((x - 50.0).abs() < 0.5);
    }

    #[test]
    fn close_path_adds_segment() {
        // Triangle: M 0 0 L 100 0 L 50 50 Z
        // side lengths: 100, ~70.7, ~70.7 → total ≈ 241.4
        let p = param_from_str("M 0 0 L 100 0 L 50 50 Z");
        let expected = 100.0 + (50.0_f64.hypot(50.0)) + (50.0_f64.hypot(50.0));
        assert!((p.total_length() - expected).abs() < EPSILON);
    }
}
