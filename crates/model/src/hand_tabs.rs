//! Tabs and start points placed by hand on an object's closed outlines. Each is kept as a place
//! in the object's own box, before its transform, so it follows the object when
//! that moves, scales, turns or flips. The job puts it at the nearest point of
//! the outline.
use crate::engraving_geometry::shape_geometry;
use crate::model::{Document, DocumentError, Point, RectangleReflection, Shape};
use kurbo::{Affine, PathEl};
use serde::{Deserialize, Serialize};

pub const MAX_HAND_TABS: usize = 500;
/// A tab asked for further than this from a closed outline is refused.
pub const REACH_MM: f64 = 5.0;
/// Parts split off an object take the tabs that lie on them.
const ON_OUTLINE_MM: f64 = 0.05;

/// Where a tab sits in its object's box: 0,0 is one corner, 1,1 the opposite.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TabAnchor {
    pub u: f64,
    pub v: f64,
}

pub(crate) fn validate(tabs: &[TabAnchor]) -> Result<(), DocumentError> {
    if tabs.len() > MAX_HAND_TABS {
        return Err(format!("An object holds at most {MAX_HAND_TABS} placed tabs").into());
    }
    if tabs
        .iter()
        .any(|tab| ![tab.u, tab.v].iter().all(|v| v.abs() <= 1e6))
    {
        return Err("A placed tab is outside its object".into());
    }
    Ok(())
}

/// The object without its transform.
fn local(shape: &Shape) -> Shape {
    let mut local = shape.clone();
    *local.transform_mut() = Default::default();
    local
}

/// Maps the unit box to the canvas through the object's own box.
fn frame(shape: &Shape) -> Option<Affine> {
    let (x, y, width, height) = local(shape).bounds();
    let mut unit = Affine::translate((x, y))
        * Affine::scale_non_uniform(
            if width > 0. { width } else { 1. },
            if height > 0. { height } else { 1. },
        );
    if let Shape::Rectangle {
        reflection: RectangleReflection { x, y },
        ..
    } = shape
    {
        let flip = |on: bool| if on { (-1., 1.) } else { (1., 0.) };
        let ((sx, tx), (sy, ty)) = (flip(*x), flip(*y));
        unit *= Affine::new([sx, 0., 0., sy, tx, ty]);
    }
    let frame = shape.transform().affine() * unit;
    let usable = frame.as_coeffs().iter().all(|c| c.is_finite())
        && frame.determinant() != 0.
        && frame.inverse().as_coeffs().iter().all(|c| c.is_finite());
    usable.then_some(frame)
}

/// Where the tabs of `shape` are on the canvas.
pub fn positions(shape: &Shape, tabs: &[TabAnchor]) -> Vec<Point> {
    if tabs.is_empty() {
        return Vec::new();
    }
    let Some(frame) = frame(shape) else {
        return Vec::new();
    };
    tabs.iter()
        .map(|tab| {
            let p = frame * kurbo::Point::new(tab.u, tab.v);
            Point { x: p.x, y: p.y }
        })
        .collect()
}

fn anchors(shape: &Shape, points: &[Point]) -> Vec<TabAnchor> {
    let Some(inverse) = frame(shape).map(|frame| frame.inverse()) else {
        return Vec::new();
    };
    points
        .iter()
        .map(|p| {
            let p = inverse * kurbo::Point::new(p.x, p.y);
            TabAnchor { u: p.x, v: p.y }
        })
        .collect()
}

/// The closed outlines of `shape` on the canvas.
fn closed_outlines(shape: &Shape) -> Vec<Vec<Point>> {
    let Ok(geometry) = shape_geometry(shape) else {
        return Vec::new();
    };
    let mut outlines = Vec::new();
    let mut current: Vec<Point> = Vec::new();
    let mut finish = |mut outline: Vec<Point>, close: bool| {
        if close && let Some(&first) = outline.first() {
            outline.push(first);
        }
        if outline.len() > 2 && outline.first() == outline.last() {
            outlines.push(outline);
        }
    };
    let at = |p: kurbo::Point| Point { x: p.x, y: p.y };
    for element in geometry.path.elements() {
        match *element {
            PathEl::MoveTo(p) => {
                finish(std::mem::take(&mut current), false);
                current.push(at(p));
            }
            PathEl::ClosePath => finish(std::mem::take(&mut current), true),
            PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => {
                current.push(at(p));
            }
        }
    }
    finish(current, false);
    outlines
}

/// The point of an outline nearest `at`: its distance along the outline, the
/// point, and how far away it is.
pub fn nearest_on(outline: &[Point], at: Point) -> Option<(f64, Point, f64)> {
    let mut best: Option<(f64, Point, f64)> = None;
    let mut along = 0.;
    for edge in outline.windows(2) {
        let (dx, dy) = (edge[1].x - edge[0].x, edge[1].y - edge[0].y);
        let length = dx.hypot(dy);
        let t = if length > 0. {
            (((at.x - edge[0].x) * dx + (at.y - edge[0].y) * dy) / (length * length)).clamp(0., 1.)
        } else {
            0.
        };
        let point = Point {
            x: edge[0].x + dx * t,
            y: edge[0].y + dy * t,
        };
        let distance = (point.x - at.x).hypot(point.y - at.y);
        if best.is_none_or(|(.., d)| distance < d) {
            best = Some((along + length * t, point, distance));
        }
        along += length;
    }
    best
}

/// The nearest point of any closed outline of `shape`, and how far away it is.
pub fn nearest_point(shape: &Shape, at: Point) -> Option<(Point, f64)> {
    nearest_among(&closed_outlines(shape), at)
}

fn nearest_among(outlines: &[Vec<Point>], at: Point) -> Option<(Point, f64)> {
    outlines
        .iter()
        .filter_map(|outline| nearest_on(outline, at))
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(_, point, distance)| (point, distance))
}

/// Tabs for `points` of the canvas, each moved onto the nearest closed outline.
pub fn place(shape: &Shape, points: &[Point]) -> Result<Vec<TabAnchor>, DocumentError> {
    let outlines = closed_outlines(shape);
    if outlines.is_empty() && !points.is_empty() {
        return Err("Tabs need a closed outline".into());
    }
    let snapped = points
        .iter()
        .map(|&at| match nearest_among(&outlines, at) {
            Some((point, distance)) if distance <= REACH_MM => Ok(point),
            _ => Err(DocumentError::from(format!(
                "The tab at {}, {} mm is not on an outline of this object",
                at.x, at.y
            ))),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let tabs = anchors(shape, &snapped);
    validate(&tabs)?;
    Ok(tabs)
}

/// Tabs for the `points` of the canvas that lie on a closed outline, and how
/// many do not. None is moved: a project says where its tabs are.
pub fn place_on_outline(shape: &Shape, points: &[Point]) -> (Vec<TabAnchor>, usize) {
    let outlines = closed_outlines(shape);
    let on: Vec<Point> = points
        .iter()
        .filter_map(|&at| nearest_among(&outlines, at))
        .filter(|(_, distance)| *distance <= ON_OUTLINE_MM)
        .map(|(point, _)| point)
        .take(MAX_HAND_TABS)
        .collect();
    let tabs = anchors(shape, &on);
    let lost = points.len() - tabs.len();
    (tabs, lost)
}

/// Start points for `points` of the canvas, each moved onto the nearest closed
/// outline; the last one asked for on an outline is the one it keeps.
pub fn place_starts(shape: &Shape, points: &[Point]) -> Result<Vec<TabAnchor>, DocumentError> {
    let outlines = closed_outlines(shape);
    if outlines.is_empty() && !points.is_empty() {
        return Err("A start point needs a closed outline".into());
    }
    let mut starts: Vec<(usize, Point)> = Vec::new();
    for &at in points {
        let nearest = outlines
            .iter()
            .enumerate()
            .filter_map(|(i, outline)| Some((i, nearest_on(outline, at)?)))
            .min_by(|a, b| a.1.2.total_cmp(&b.1.2));
        let Some((outline, (_, point, _))) = nearest.filter(|(_, (.., d))| *d <= REACH_MM) else {
            return Err(format!(
                "The start point at {}, {} mm is not on an outline of this object",
                at.x, at.y
            )
            .into());
        };
        starts.retain(|&(other, _)| other != outline);
        starts.push((outline, point));
    }
    let points: Vec<Point> = starts.into_iter().map(|(_, point)| point).collect();
    let starts = anchors(shape, &points);
    validate(&starts)?;
    Ok(starts)
}

/// The tabs of `from` that lie on the outlines of `part`, split off it.
pub fn split(from: &Shape, tabs: &[TabAnchor], part: &Shape) -> Vec<TabAnchor> {
    if tabs.is_empty() {
        return Vec::new();
    }
    let outlines = closed_outlines(part);
    let kept: Vec<Point> = positions(from, tabs)
        .into_iter()
        .filter(|&p| nearest_among(&outlines, p).is_some_and(|(_, d)| d <= ON_OUTLINE_MM))
        .collect();
    anchors(part, &kept)
}

/// The same outline drawn through another transform or at another size: its
/// box carries the tabs.
fn same_outline(before: &Shape, after: &Shape) -> bool {
    match (before, after) {
        (Shape::Rectangle { .. }, Shape::Rectangle { .. })
        | (Shape::Ellipse { .. }, Shape::Ellipse { .. })
        | (Shape::RegularPolygon { .. }, Shape::RegularPolygon { .. })
        | (Shape::Star { .. }, Shape::Star { .. }) => true,
        _ => local(before) == local(after),
    }
}

impl Document {
    /// After an edit from `previous`, tabs and start points of objects whose outline itself
    /// changed (nodes edited, text retyped, converted to a path) stay where
    /// they were on the canvas; the job moves them to the new outline.
    pub fn keep_hand_tabs(&mut self, previous: &Document) {
        for assignment in &mut self.processing_settings {
            if assignment.hand_tabs.is_empty() && assignment.start_points.is_empty() {
                continue;
            }
            let id = assignment.shape_id;
            let find =
                |document: &Document| document.shapes.iter().position(|shape| shape.id() == id);
            let (Some(before), Some(after)) = (
                find(previous).map(|i| &previous.shapes[i]),
                self.shapes.iter().find(|shape| shape.id() == id),
            ) else {
                continue;
            };
            let Ok(old) = previous.vector_assignment(id) else {
                continue;
            };
            if before == after || same_outline(before, after) {
                continue;
            }
            for (old, placed) in [
                (&old.hand_tabs, &mut assignment.hand_tabs),
                (&old.start_points, &mut assignment.start_points),
            ] {
                if old == placed {
                    *placed = anchors(after, &positions(before, placed));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle() -> Shape {
        Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 10.,
            y: 20.,
            width: 40.,
            height: 20.,
        }
    }

    fn close(a: Point, b: (f64, f64)) {
        assert!(
            (a.x - b.0).abs() < 1e-9 && (a.y - b.1).abs() < 1e-9,
            "{a:?} instead of {b:?}"
        );
    }

    #[test]
    fn a_tab_snaps_to_the_outline_and_follows_every_transform() {
        let shape = rectangle();
        let tabs = place(&shape, &[Point { x: 20., y: 21. }]).unwrap();
        close(positions(&shape, &tabs)[0], (20., 20.));
        let mut resized = shape.clone();
        resized.set_bounds(100., 50., 80., 10., 300., 300.).unwrap();
        close(positions(&resized, &tabs)[0], (120., 50.));
        // A quarter turn about the canvas origin, then twice as wide.
        let mut turned = shape.clone();
        turned
            .retransform(
                Affine::scale_non_uniform(2., 1.)
                    * Affine::rotate(std::f64::consts::FRAC_PI_2)
                    * Affine::translate((0., -100.)),
            )
            .unwrap();
        close(positions(&turned, &tabs)[0], (160., 20.));
        let mut flipped = shape;
        if let Shape::Rectangle { reflection, .. } = &mut flipped {
            reflection.x = true;
        }
        close(positions(&flipped, &tabs)[0], (40., 20.));
    }

    #[test]
    fn tabs_off_an_outline_or_on_an_open_line_are_refused() {
        let far = place(&rectangle(), &[Point { x: 30., y: 30. }]).unwrap_err();
        assert!(far.to_string().contains("not on an outline"), "{far}");
        let line = Shape::Path {
            id: 1,
            points: vec![Point { x: 0., y: 0. }, Point { x: 10., y: 0. }],
            transform: Default::default(),
        };
        let open = place(&line, &[Point { x: 5., y: 0. }]).unwrap_err();
        assert_eq!(open.to_string(), "Tabs need a closed outline");
        assert!(place(&line, &[]).unwrap().is_empty());
        let many = vec![Point { x: 20., y: 20. }; MAX_HAND_TABS + 1];
        assert!(place(&rectangle(), &many).is_err());
    }
}
