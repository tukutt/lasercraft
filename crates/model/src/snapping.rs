//! Snapping: where a dragged box or point lands near other objects' edges,
//! centres and nodes, the bed, construction lines or the grid.
//!
//! Studio snaps within about four screen pixels, so the distance shrinks in
//! millimetres as you zoom in; callers pass it as `tolerance` in millimetres.
//! The GUI snaps move drags, handle resizes and new shapes, and draws the
//! returned lines as smart guides; `snap_position` asks the same from CLI/MCP.
use crate::{
    composition::TargetBounds,
    construction::ConstructionLine,
    model::{Document, Point, Shape},
};
use serde::{Deserialize, Serialize};

/// Studio's snap distance in screen pixels.
pub const SNAP_PIXELS: f64 = 4.;

/// Which way a line runs: a vertical line sits at an x, a horizontal one at a y.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Horizontal,
    Vertical,
}

/// A smart guide to draw: the line the snapped box now shares with an object.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapLine {
    pub orientation: Orientation,
    pub position: f64,
    /// Extent along the line, covering the moving box and what it met.
    pub from: f64,
    pub to: f64,
}

/// The correction that snaps a moving box, and the smart guides it lands on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    pub dx: f64,
    pub dy: f64,
    pub lines: Vec<SnapLine>,
}

#[derive(Clone, Copy, Debug)]
struct Line {
    at: f64,
    /// Extent across the other axis; none for construction lines.
    span: Option<(f64, f64)>,
}

/// Everything a drag can snap to, gathered once from the document.
#[derive(Clone, Debug, Default)]
pub struct Targets {
    xs: Vec<Line>,
    ys: Vec<Line>,
    /// Construction lines that are neither horizontal nor vertical.
    slanted: Vec<ConstructionLine>,
    /// Where two construction lines cross, one at least slanted.
    crossings: Vec<Point>,
    grid: Option<f64>,
}

impl Targets {
    /// The bed and every shape except `moving` (edges, centres and nodes),
    /// the visible construction lines, and the grid when `grid` gives its spacing.
    pub fn new(document: &Document, moving: &[u64], grid: Option<f64>) -> Self {
        let mut targets = Self {
            grid: grid.filter(|g| g.is_finite() && *g > 0.),
            ..Self::default()
        };
        targets.add_box((0., 0., document.width_mm, document.height_mm));
        for shape in document.shapes.iter().filter(|s| !moving.contains(&s.id())) {
            targets.add_box(shape.bounds());
            for p in nodes(shape) {
                targets.xs.push(Line {
                    at: p.x,
                    span: Some((p.y, p.y)),
                });
                targets.ys.push(Line {
                    at: p.y,
                    span: Some((p.x, p.x)),
                });
            }
        }
        let lines = document.construction.visible();
        for (index, line) in lines.iter().enumerate() {
            let at = |at| Line { at, span: None };
            match line.angle_degrees {
                0. => targets.ys.push(at(line.y)),
                90. => targets.xs.push(at(line.x)),
                _ => targets.slanted.push(*line),
            }
            let slanted = |line: &ConstructionLine| ![0., 90.].contains(&line.angle_degrees);
            targets.crossings.extend(
                lines[..index]
                    .iter()
                    .filter(|other| slanted(other) || slanted(line))
                    .filter_map(|other| line.crossing(other)),
            );
        }
        targets.xs.retain(|l| l.at.is_finite());
        targets.ys.retain(|l| l.at.is_finite());
        targets
    }
    fn add_box(&mut self, (x, y, w, h): (f64, f64, f64, f64)) {
        for at in [x, x + w / 2., x + w] {
            self.xs.push(Line {
                at,
                span: Some((y, y + h)),
            });
        }
        for at in [y, y + h / 2., y + h] {
            self.ys.push(Line {
                at,
                span: Some((x, x + w)),
            });
        }
    }

    /// Snap a moving box by its edges and centre (a point when it has no size).
    pub fn snap_box(&self, b: TargetBounds, tolerance: f64) -> Snap {
        let xs = [b.x, b.x + b.width / 2., b.x + b.width];
        let ys = [b.y, b.y + b.height / 2., b.y + b.height];
        self.snap(&xs, &ys, tolerance)
    }

    /// Snap moving x and y coordinates: each axis moves by the smallest
    /// correction within `tolerance` that puts one of its coordinates on a
    /// target. An empty list leaves that axis alone. Where two construction
    /// lines cross wins; a slanted line takes what the axes leave free.
    pub fn snap(&self, xs: &[f64], ys: &[f64], tolerance: f64) -> Snap {
        let on_x = self.offset(&self.xs, xs, tolerance);
        let on_y = self.offset(&self.ys, ys, tolerance);
        let (dx, dy) = self
            .slanted_offset(xs, ys, (on_x, on_y), tolerance)
            .unwrap_or((on_x.unwrap_or(0.), on_y.unwrap_or(0.)));
        let moved = |v: &[f64], d: f64| v.iter().map(|c| c + d).collect::<Vec<_>>();
        let (xs, ys) = (moved(xs, dx), moved(ys, dy));
        let mut lines = Vec::new();
        for (orientation, lines_on, along, across) in [
            (Orientation::Vertical, &self.xs, &xs, &ys),
            (Orientation::Horizontal, &self.ys, &ys, &xs),
        ] {
            let (low, high) = across
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
                    (l.min(*v), h.max(*v))
                });
            for line in lines_on {
                let Some((from, to)) = line.span else {
                    continue;
                };
                if !along.iter().any(|c| (c - line.at).abs() <= 1e-6) {
                    continue;
                }
                // One smart guide per line, reaching everything on it.
                let (from, to) = (from.min(low), to.max(high));
                match lines.iter_mut().find(|l: &&mut SnapLine| {
                    l.orientation == orientation && (l.position - line.at).abs() <= 1e-6
                }) {
                    Some(l) => (l.from, l.to) = (l.from.min(from), l.to.max(to)),
                    None => lines.push(SnapLine {
                        orientation,
                        position: line.at,
                        from,
                        to,
                    }),
                }
            }
        }
        Snap { dx, dy, lines }
    }

    /// The move that puts one of the points on a crossing or a slanted line.
    fn slanted_offset(
        &self,
        xs: &[f64],
        ys: &[f64],
        axes: (Option<f64>, Option<f64>),
        tolerance: f64,
    ) -> Option<(f64, f64)> {
        let points = || {
            xs.iter()
                .flat_map(|&x| ys.iter().map(move |&y| Point { x, y }))
                .filter(|p| p.x.is_finite() && p.y.is_finite())
        };
        let nearest = |moves: &mut dyn Iterator<Item = (f64, f64)>| {
            moves
                .filter(|(dx, dy)| dx.hypot(*dy) <= tolerance)
                .min_by(|a, b| a.0.hypot(a.1).total_cmp(&b.0.hypot(b.1)))
        };
        let crossing = nearest(&mut points().flat_map(|p| {
            self.crossings
                .iter()
                .map(move |at| (at.x - p.x, at.y - p.y))
        }));
        if crossing.is_some() {
            return crossing;
        }
        let lines = || points().flat_map(|p| self.slanted.iter().map(move |line| (p, line)));
        match axes {
            (Some(_), Some(_)) => None,
            (None, None) => nearest(&mut lines().map(|(p, line)| line.offset_from(p))),
            // Along the axis still free, to where the line passes.
            (Some(dx), None) => nearest(&mut lines().filter_map(|(p, line)| {
                let at = line.crossing(&ConstructionLine::vertical(p.x + dx))?;
                Some((0., at.y - p.y))
            }))
            .map(|(_, dy)| (dx, dy)),
            (None, Some(dy)) => nearest(&mut lines().filter_map(|(p, line)| {
                let at = line.crossing(&ConstructionLine::horizontal(p.y + dy))?;
                Some((at.x - p.x, 0.))
            }))
            .map(|(dx, _)| (dx, dy)),
        }
    }

    fn offset(&self, lines: &[Line], moving: &[f64], tolerance: f64) -> Option<f64> {
        let mut best: Option<f64> = None;
        let mut consider = |offset: f64| {
            if offset.is_finite()
                && offset.abs() <= tolerance
                && best.is_none_or(|b| offset.abs() < b.abs())
            {
                best = Some(offset);
            }
        };
        for c in moving.iter().filter(|c| c.is_finite()) {
            for line in lines {
                consider(line.at - c);
            }
            if let Some(g) = self.grid {
                consider((c / g).round() * g - c);
            }
        }
        best
    }
}

/// A shape's nodes in world millimetres: line ends, corners and vertices.
/// Curves and text snap by their bounds only.
fn nodes(shape: &Shape) -> Vec<Point> {
    match shape {
        Shape::Line { .. } => shape
            .world_line_endpoints()
            .map(Vec::from)
            .unwrap_or_default(),
        Shape::Rectangle { .. } => shape
            .world_rectangle_corners()
            .map(|c| c[..4].to_vec())
            .unwrap_or_default(),
        Shape::Path { .. } => shape.world_path_points().unwrap_or_default(),
        Shape::RegularPolygon {
            nominal_width,
            nominal_height,
            count,
            transform,
            ..
        } => crate::primitives::world_vertices(
            *nominal_width,
            *nominal_height,
            *count,
            None,
            *transform,
        )
        .unwrap_or_default(),
        Shape::Star {
            nominal_width,
            nominal_height,
            count,
            inner_scale,
            transform,
            ..
        } => crate::primitives::world_vertices(
            *nominal_width,
            *nominal_height,
            *count,
            Some(*inner_scale),
            *transform,
        )
        .unwrap_or_default(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(shapes: Vec<Shape>) -> Document {
        Document {
            shapes,
            ..Document::default()
        }
    }
    fn rect(id: u64, x: f64, y: f64, width: f64, height: f64) -> Shape {
        Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x,
            y,
            width,
            height,
            transform: Default::default(),
        }
    }
    fn bounds(x: f64, y: f64, width: f64, height: f64) -> TargetBounds {
        TargetBounds {
            x,
            y,
            width,
            height,
        }
    }

    /// Studio's drag table: B's left edge at 91.04 mm, about 0.34 mm per
    /// screen pixel, so 4 px is 1.36 mm. A lands on B within 4 px and stays
    /// put at 5 px.
    #[test]
    fn studio_drag_table_snaps_within_four_pixels() {
        let targets = Targets::new(&document(vec![rect(2, 91.04, 150., 20., 20.)]), &[1], None);
        let tolerance = SNAP_PIXELS * 0.34;
        for (left, snapped) in [
            (90.36, true),
            (90.02, true),
            (89.68, true),
            (89.34, false),
            (85.0, false),
        ] {
            let snap = targets.snap_box(bounds(left, 20., 8., 10.), tolerance);
            let landed = left + snap.dx;
            if snapped {
                assert!((landed - 91.04).abs() < 1e-9, "{left} landed at {landed}");
                assert_eq!(snap.lines.len(), 1);
                let line = snap.lines[0];
                assert_eq!(line.orientation, Orientation::Vertical);
                // The smart guide reaches from the moving box down to B.
                assert_eq!((line.from, line.to), (20., 170.));
            } else {
                assert_eq!(snap, Snap::default(), "{left}");
            }
        }
    }

    #[test]
    fn centres_nodes_lines_and_grid_snap_and_the_nearest_wins() {
        let line = Shape::Line {
            id: 3,
            start: Point { x: 200., y: 40. },
            end_point: Point { x: 30., y: 30. },
            transform: Default::default(),
        };
        let mut doc = document(vec![rect(2, 100., 100., 40., 20.), line]);
        doc.construction.lines = vec![ConstructionLine::horizontal(250.5)];
        let targets = Targets::new(&doc, &[], None);
        // Centre to centre: box centre 119.5 -> 120.
        let snap = targets.snap_box(bounds(109.5, 0., 20., 4.), 1.);
        assert!((snap.dx - 0.5).abs() < 1e-9);
        // A point near the line's end node (230, 70) snaps on both axes.
        let snap = targets.snap(&[229.4], &[70.3], 1.);
        assert!((snap.dx - 0.6).abs() < 1e-9 && (snap.dy + 0.3).abs() < 1e-9);
        // The nearer of two candidates wins: the line at 250.5 is 0.2 away.
        let snap = targets.snap(&[], &[250.3], 1.);
        assert!((snap.dy - 0.2).abs() < 1e-9);
        // Construction lines draw no smart line; they are already on screen.
        assert!(snap.lines.is_empty());
        // The grid snaps where nothing else is near.
        let grid = Targets::new(&doc, &[], Some(5.));
        let snap = grid.snap(&[64.8], &[], 0.5);
        assert!((snap.dx - 0.2).abs() < 1e-9);
        assert_eq!(targets.snap(&[64.8], &[], 0.5), Snap::default());
    }

    #[test]
    fn points_snap_to_slanted_lines_and_where_lines_cross() {
        let mut doc = document(Vec::new());
        let diagonal = ConstructionLine {
            x: 100.,
            y: 100.,
            angle_degrees: 45.,
        };
        doc.construction.lines = vec![
            diagonal,
            ConstructionLine::vertical(120.),
            ConstructionLine {
                angle_degrees: 135.,
                ..diagonal
            },
        ];
        let at = |doc: &Document, x: f64, y: f64| {
            let snap = Targets::new(doc, &[], None).snap(&[x], &[y], 1.);
            ((x + snap.dx) * 1e6, (y + snap.dy) * 1e6)
        };
        let close = |a: (f64, f64), x: f64, y: f64| {
            assert!(
                (a.0 / 1e6 - x).abs() < 1e-5 && (a.1 / 1e6 - y).abs() < 1e-5,
                "{a:?}"
            );
        };
        // Straight onto the diagonal, not along an axis.
        close(at(&doc, 61., 60.), 60.5, 60.5);
        // Too far from it.
        close(at(&doc, 62., 60.), 62., 60.);
        // Where the diagonals cross, and where one meets the vertical line.
        close(at(&doc, 100.6, 100.1), 100., 100.);
        close(at(&doc, 119.5, 120.5), 120., 120.);
        // On the bed's middle in x, which leaves y to meet the diagonal.
        close(at(&doc, 150.4, 150.8), 150., 150.);
        // A box lands by its corner.
        let snap = Targets::new(&doc, &[], None).snap_box(bounds(30.6, 30., 7., 3.), 1.);
        assert!((snap.dx + 0.3).abs() < 1e-9 && (snap.dy - 0.3).abs() < 1e-9);
        // Only one axis moves: a slanted line cannot say where.
        assert_eq!(
            Targets::new(&doc, &[], None).snap(&[61.], &[], 1.),
            Snap::default()
        );
        doc.construction.hidden = true;
        close(at(&doc, 61., 60.), 61., 60.);
    }

    #[test]
    fn moving_shapes_never_snap_to_themselves() {
        let doc = document(vec![rect(1, 50.3, 50.3, 10., 10.)]);
        let snap = Targets::new(&doc, &[1], None).snap_box(bounds(50.3, 50.3, 10., 10.), 1.);
        assert_eq!(snap, Snap::default());
    }
}
