//! Slots, tabs and finger joints drawn for one material thickness, found by
//! their size and resized to another.
//!
//! Every closed contour is walked with the material on its left. Three edges
//! in a row, two of them parallel walls, are then a slot when both corners
//! between them turn away from the material and a tab when both turn into it.
//! A finger joint is as deep as the material is thick: its floor is the edge
//! at the foot of walls that long. Widths change by moving the walls, depths
//! by moving the floor; a change that would move the outside of the part is
//! never offered.
use crate::composition::{self, CompositionError, SelectionTarget};
use crate::compound::{CompoundOutline, OutlineContour};
use crate::curves::{CurveSegment, CurveTransform};
use crate::model::{Document, Point, Shape};
use crate::path_ops::{append_contour, drop_collinear, path_contours, world_path};
use kurbo::{BezPath, Line, Shape as _, Vec2};
use serde::{Deserialize, Serialize};

/// The widest slot searched for or made, in millimetres.
pub const MAX_SLOT_MM: f64 = 50.;
/// The loosest match, in millimetres.
pub const MAX_TOLERANCE_MM: f64 = 2.;
/// Walls this close to square (sine of the angle) count as square.
const SQUARE: f64 = 0.01;
/// The outside of a part may not move by more than this, in millimetres.
const SAME_MM: f64 = 1e-6;
/// The shortest edge left after resizing, in millimetres.
const MIN_EDGE_MM: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SlotKind {
    /// A notch or hole as wide as the material.
    Slot,
    /// A tab as wide as the material.
    Tab,
    /// A finger joint as deep as the material.
    Depth,
}

/// Which wall moves when a slot or tab changes width.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MovingSide {
    /// Both walls, by half each.
    #[default]
    Both,
    /// Only the left wall, or the top one of a level slot.
    LeftOrTop,
    /// Only the right wall, or the bottom one of a level slot.
    RightOrBottom,
}

/// What to look for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SlotSearch {
    /// The thickness the part was drawn for, in mm.
    #[schemars(range(min = 0.0, max = MAX_SLOT_MM))]
    pub width_mm: f64,
    /// How far from it a slot may be and still match, in mm. Default 0.1.
    #[serde(default = "default_tolerance")]
    #[schemars(range(min = 0.0, max = MAX_TOLERANCE_MM))]
    pub tolerance_mm: f64,
    /// Default slots and depths.
    #[serde(default = "default_kinds")]
    #[schemars(length(min = 1, max = 3))]
    pub kinds: Vec<SlotKind>,
}
fn default_tolerance() -> f64 {
    0.1
}
fn default_kinds() -> Vec<SlotKind> {
    vec![SlotKind::Slot, SlotKind::Depth]
}

/// One slot, tab or finger joint found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SlotMatch {
    pub shape: u64,
    pub kind: SlotKind,
    /// Its width or depth as drawn, in mm.
    pub size_mm: f64,
    /// The edges that can move, on the bed.
    pub edges: Vec<(Point, Point)>,
}

/// A contour with the material on the left of every edge.
struct Contour {
    shape: u64,
    outline: OutlineContour,
    /// Its outside is the outside of a part.
    outer: bool,
}

/// An edge of a contour and how far it moves towards its left, into the
/// material.
type Shift = (usize, f64);

struct Found {
    contour: usize,
    kind: SlotKind,
    size: f64,
    edges: Vec<usize>,
}

fn invalid(message: impl Into<String>) -> CompositionError {
    CompositionError::validation(message)
}
fn vec(a: Point, b: Point) -> Vec2 {
    Vec2::new(b.x - a.x, b.y - a.y)
}

impl Contour {
    fn len(&self) -> usize {
        self.outline.segments.len()
    }
    /// Where edge `i` starts, counting round the contour.
    fn point(&self, i: usize) -> Point {
        match i % self.len() {
            0 => self.outline.start,
            i => self.outline.segments[i - 1].to(),
        }
    }
    /// Edge `i` when it is straight.
    fn edge(&self, i: usize) -> Option<(Point, Point)> {
        matches!(
            self.outline.segments[i % self.len()],
            CurveSegment::Line { .. }
        )
        .then(|| (self.point(i), self.point(i + 1)))
    }
    /// The corner where edge `i` starts, square and between straight edges:
    /// whether it turns away from the material, into the empty side.
    fn hollow(&self, i: usize) -> Option<bool> {
        let (a, b) = self.edge(i + self.len() - 1)?;
        let (_, c) = self.edge(i)?;
        let (u, v) = (vec(a, b), vec(b, c));
        (u.dot(v).abs() <= SQUARE * u.hypot() * v.hypot()).then(|| u.cross(v) < 0.)
    }
    fn length(&self, i: usize) -> f64 {
        vec(self.point(i), self.point(i + 1)).hypot()
    }
    fn path(&self) -> BezPath {
        contour_path(&self.outline)
    }

    /// The contour with edges moved; `None` when they no longer fit.
    fn shifted(&self, shifts: &[Shift]) -> Option<OutlineContour> {
        let n = self.len();
        let mut moves = vec![0.; n];
        for (edge, by) in shifts {
            moves[*edge] += by;
        }
        // The line edge `i` ends up on.
        let line = |i: usize| -> Option<Line> {
            let (a, b) = self.edge(i)?;
            let d = vec(a, b);
            let left = Vec2::new(d.y, -d.x) / d.hypot() * -moves[i % n];
            Some(Line::new(
                kurbo::Point::new(a.x, a.y) + left,
                kurbo::Point::new(b.x, b.y) + left,
            ))
        };
        let corner = |i: usize| -> Option<Point> {
            let before = (i + n - 1) % n;
            if moves[before] == 0. && moves[i % n] == 0. {
                return Some(self.point(i));
            }
            let p = line(before)?.crossing_point(line(i)?)?;
            Some(Point { x: p.x, y: p.y })
        };
        let corners: Vec<Point> = (0..n).map(corner).collect::<Option<_>>()?;
        let mut segments = self.outline.segments.clone();
        for (i, segment) in segments.iter_mut().enumerate() {
            let (from, to) = (corners[i], corners[(i + 1) % n]);
            if let CurveSegment::Line { to: end } = segment {
                let (now, before) = (vec(from, to), vec(self.point(i), *end));
                if now.dot(before) < MIN_EDGE_MM * before.hypot() {
                    return None;
                }
                *end = to;
            }
        }
        Some(OutlineContour {
            start: corners[0],
            segments,
            closed: true,
        })
    }

    /// Whether moving these edges leaves the outside of the part in place.
    fn keeps_outside(&self, shifts: &[Shift]) -> bool {
        let Some(moved) = self.shifted(shifts) else {
            return false;
        };
        let (a, b) = (
            self.path().bounding_box(),
            contour_path(&moved).bounding_box(),
        );
        !self.outer
            || [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1]
                .iter()
                .all(|d| d.abs() < SAME_MM)
    }
}

fn contour_path(outline: &OutlineContour) -> BezPath {
    let mut path = BezPath::new();
    append_contour(&mut path, &outline.canonical_source_geometry(), true);
    path
}

/// Every closed contour of the targets, material on the left. Text and images
/// have none. A contour inside an odd number of others is a hole, whether it
/// belongs to the same shape or was drawn as one of its own.
fn contours(document: &Document, ids: &[u64]) -> Vec<Contour> {
    let mut found = Vec::new();
    for shape in document.shapes.iter().filter(|s| ids.contains(&s.id())) {
        if matches!(shape, Shape::Text { .. } | Shape::Code { .. }) {
            continue;
        }
        let Ok(path) = world_path(shape) else {
            continue;
        };
        let Ok(outlines) = path_contours(&path) else {
            continue;
        };
        found.extend(
            outlines
                .into_iter()
                .map(|o| (shape.id(), drop_collinear(o))),
        );
    }
    let paths: Vec<BezPath> = found.iter().map(|(_, o)| contour_path(o)).collect();
    let mut out = Vec::new();
    for (i, (shape, outline)) in found.into_iter().enumerate() {
        let start = kurbo::Point::new(outline.start.x, outline.start.y);
        let depth = (paths.iter().enumerate())
            .filter(|(j, p)| *j != i && p.winding(start) != 0)
            .count();
        let outer = depth % 2 == 0;
        // In coordinates that grow downwards a positive area has its inside
        // where `cross` is positive: on the left here.
        let outline = if (paths[i].area() > 0.) == outer {
            outline
        } else {
            reversed(outline)
        };
        out.push(Contour {
            shape,
            outline,
            outer,
        });
    }
    out
}

fn reversed(outline: OutlineContour) -> OutlineContour {
    let path = contour_path(&outline).reverse_subpaths();
    path_contours(&path)
        .ok()
        .and_then(|contours| contours.into_iter().next())
        .map_or(outline, drop_collinear)
}

fn check(search: &SlotSearch) -> Result<(), CompositionError> {
    if !(search.width_mm > 0. && search.width_mm <= MAX_SLOT_MM) {
        return Err(invalid(
            "The slot width must be more than 0 and at most 50 mm",
        ));
    }
    if !(0. ..=MAX_TOLERANCE_MM).contains(&search.tolerance_mm)
        || search.tolerance_mm >= search.width_mm
    {
        return Err(invalid(
            "The tolerance must be from 0 to 2 mm and smaller than the width",
        ));
    }
    if search.kinds.is_empty() {
        return Err(invalid("Choose slots, tabs or depths to look for"));
    }
    Ok(())
}

fn find(contours: &[Contour], search: &SlotSearch) -> Vec<Found> {
    let fits = |size: f64| (size - search.width_mm).abs() <= search.tolerance_mm + 1e-9;
    let wants = |kind| search.kinds.contains(&kind);
    let mut found: Vec<Found> = Vec::new();
    for (index, contour) in contours.iter().enumerate() {
        let n = contour.len();
        if n < 4 {
            continue;
        }
        for i in 0..n {
            let (before, after) = ((i + n - 1) % n, (i + 1) % n);
            let (Some(first), Some(second)) = (contour.hollow(i), contour.hollow(after)) else {
                continue;
            };
            let mut add = |kind, size, edges: Vec<usize>| {
                let known = |f: &Found| f.contour == index && f.kind == kind && f.edges == edges;
                let probe: Vec<Shift> = edges.iter().map(|e| (*e, 1e-3)).collect();
                if !found.iter().any(known) && contour.keeps_outside(&probe) {
                    found.push(Found {
                        contour: index,
                        kind,
                        size,
                        edges,
                    });
                }
            };
            let size = contour.length(i);
            if first == second && fits(size) {
                let kind = if first { SlotKind::Slot } else { SlotKind::Tab };
                if wants(kind) {
                    let mut walls = vec![before, after];
                    walls.sort_unstable();
                    add(kind, size, walls);
                }
            }
            // A floor: the wall at each hollow end is as long as the material
            // is thick; a sharp end is the side of the part.
            if wants(SlotKind::Depth) && contour.outer && (first || second) {
                let walls = [(first, before), (second, after)];
                let depths: Vec<f64> = (walls.iter().filter(|(hollow, _)| *hollow))
                    .map(|(_, wall)| contour.length(*wall))
                    .collect();
                // The wall's other end must stand out, or it is no finger.
                let stands = (!first || contour.hollow(before) == Some(false))
                    && (!second || contour.hollow(after + 1) == Some(false));
                if stands && depths.iter().all(|d| fits(*d)) {
                    add(SlotKind::Depth, depths[0], vec![i]);
                }
            }
        }
    }
    found
}

/// The slots, tabs and finger joints among `targets` that match `search`.
pub fn find_slots(
    document: &Document,
    targets: &[SelectionTarget],
    search: &SlotSearch,
) -> Result<Vec<SlotMatch>, CompositionError> {
    check(search)?;
    let contours = contours(document, &composition::resolve_targets(document, targets)?);
    Ok(find(&contours, search)
        .into_iter()
        .map(|found| {
            let contour = &contours[found.contour];
            SlotMatch {
                shape: contour.shape,
                kind: found.kind,
                size_mm: found.size,
                edges: (found.edges.iter())
                    .map(|&i| (contour.point(i), contour.point(i + 1)))
                    .collect(),
            }
        })
        .collect())
}

/// `document` with every match resized to `width_mm`, and the ids of the
/// shapes that changed. The outside of each part stays where it is.
pub fn resize_slots(
    document: &Document,
    targets: &[SelectionTarget],
    search: &SlotSearch,
    width_mm: f64,
    side: MovingSide,
) -> Result<(Document, Vec<u64>), CompositionError> {
    check(search)?;
    if !(width_mm > 0. && width_mm <= MAX_SLOT_MM) {
        return Err(invalid(
            "The new width must be more than 0 and at most 50 mm",
        ));
    }
    let contours = contours(document, &composition::resolve_targets(document, targets)?);
    let found = find(&contours, search);
    if found.is_empty() {
        return Err(invalid(
            "No slot, tab or finger joint of that width was found",
        ));
    }
    let mut shifts: Vec<Vec<Shift>> = vec![Vec::new(); contours.len()];
    for f in &found {
        let grow = width_mm - f.size;
        let contour = &contours[f.contour];
        let shifts = &mut shifts[f.contour];
        // A slot grows into the material, a tab out of it.
        let grow = if f.kind == SlotKind::Tab { -grow } else { grow };
        match f.edges[..] {
            [floor] => shifts.push((floor, grow)),
            [a, b] => {
                let middle = |i: usize| {
                    let (p, q) = (contour.point(i), contour.point(i + 1));
                    Vec2::new(p.x + q.x, p.y + q.y)
                };
                let across = middle(b) - middle(a);
                let a_first = if across.x.abs() > across.y.abs() {
                    across.x > 0.
                } else {
                    across.y > 0.
                };
                let (left, right) = if a_first { (a, b) } else { (b, a) };
                match side {
                    MovingSide::Both => {
                        shifts.extend([(left, grow / 2.), (right, grow / 2.)]);
                    }
                    MovingSide::LeftOrTop => shifts.push((left, grow)),
                    MovingSide::RightOrBottom => shifts.push((right, grow)),
                }
            }
            _ => {}
        }
    }
    let mut next = document.clone();
    let mut changed: Vec<u64> = Vec::new();
    for id in found.iter().map(|f| contours[f.contour].shape) {
        if changed.contains(&id) {
            continue;
        }
        let mut outline = CompoundOutline {
            contours: Vec::new(),
        };
        for (contour, shifts) in contours.iter().zip(&shifts).filter(|(c, _)| c.shape == id) {
            let moved = contour
                .shifted(shifts)
                .filter(|_| contour.keeps_outside(shifts))
                .ok_or_else(|| {
                    invalid(format!(
                        "The new width doesn't fit in shape #{id}; choose another width or side"
                    ))
                })?;
            outline.contours.push(moved);
        }
        outline.validate().map_err(|e| invalid(e.to_string()))?;
        if let Some(shape) = next.shapes.iter_mut().find(|s| s.id() == id) {
            *shape = Shape::Outline {
                id,
                outline,
                transform: CurveTransform::default(),
            };
        }
        changed.push(id);
    }
    Ok((next, changed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RectangleReflection;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn path(id: u64, points: &[(f64, f64)]) -> Shape {
        let mut points: Vec<_> = points.iter().map(|(x, y)| p(*x, *y)).collect();
        points.push(points[0]);
        Shape::Path {
            id,
            points,
            transform: Default::default(),
        }
    }
    fn hole(id: u64, x: f64, y: f64, width: f64, height: f64) -> Shape {
        Shape::Rectangle {
            id,
            reflection: RectangleReflection::default(),
            corners: Default::default(),
            x,
            y,
            width,
            height,
            transform: Default::default(),
        }
    }
    /// An 80 × 50 mm panel with a 3 mm notch in its top edge (30 to 33) and a
    /// 3 mm deep finger joint on its bottom edge.
    const PANEL: [(f64, f64); 16] = [
        (0., 0.),
        (30., 0.),
        (30., 20.),
        (33., 20.),
        (33., 0.),
        (80., 0.),
        (80., 47.),
        (60., 47.),
        (60., 50.),
        (45., 50.),
        (45., 47.),
        (30., 47.),
        (30., 50.),
        (15., 50.),
        (15., 47.),
        (0., 47.),
    ];
    fn document(shapes: Vec<Shape>) -> (Document, Vec<SelectionTarget>) {
        let targets = (shapes.iter())
            .map(|s| SelectionTarget::Shape { id: s.id() })
            .collect();
        let document = Document {
            shapes,
            ..Default::default()
        };
        (document, targets)
    }
    fn search(kinds: &[SlotKind]) -> SlotSearch {
        SlotSearch {
            width_mm: 3.,
            tolerance_mm: 0.1,
            kinds: kinds.to_vec(),
        }
    }
    fn corners(document: &Document, index: usize) -> Vec<(f64, f64)> {
        let path = world_path(&document.shapes[index]).unwrap();
        let mut corners: Vec<_> = path
            .segments()
            .map(|s| {
                let p = kurbo::ParamCurve::start(&s);
                ((p.x * 1e6).round() / 1e6, (p.y * 1e6).round() / 1e6)
            })
            .collect();
        corners.sort_by(|a, b| a.partial_cmp(b).unwrap());
        corners
    }
    fn sorted(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
        let mut points = points.to_vec();
        points.sort_by(|a, b| a.partial_cmp(b).unwrap());
        points
    }

    #[test]
    fn a_panel_drawn_for_3_mm_fits_3_2_mm_and_keeps_its_outside() {
        use SlotKind::*;
        // Whichever way the outline was drawn.
        for backwards in [false, true] {
            let mut points = PANEL.to_vec();
            if backwards {
                points.reverse();
            }
            let (d, targets) = document(vec![path(1, &points), hole(2, 50., 10., 20., 3.)]);
            let found = find_slots(&d, &targets, &search(&[Slot, Depth])).unwrap();
            let count = |kind| found.iter().filter(|f| f.kind == kind).count();
            // The notch and the hole; three floors between and beside the fingers.
            assert_eq!((count(Slot), count(Depth)), (2, 3), "{found:?}");
            for (side, left, right, top, bottom) in [
                (MovingSide::Both, 29.9, 33.1, 9.9, 13.1),
                (MovingSide::LeftOrTop, 29.8, 33., 9.8, 13.),
                (MovingSide::RightOrBottom, 30., 33.2, 10., 13.2),
            ] {
                let wanted = search(&[Slot, Depth]);
                let (next, changed) = resize_slots(&d, &targets, &wanted, 3.2, side).unwrap();
                assert_eq!(changed, [1, 2]);
                let expected = PANEL.map(|(x, y)| {
                    let x = match (x, y) {
                        (30., 0. | 20.) => left,
                        (33., _) => right,
                        _ => x,
                    };
                    (x, if y == 47. { 46.8 } else { y })
                });
                assert_eq!(corners(&next, 0), sorted(&expected), "{side:?}");
                let expected = [(50., top), (70., top), (70., bottom), (50., bottom)];
                assert_eq!(corners(&next, 1), sorted(&expected), "{side:?}");
            }
        }
    }

    #[test]
    fn slots_are_found_in_turned_parts_and_only_within_the_tolerance() {
        let turn = kurbo::Affine::rotate(0.5);
        let points: Vec<_> = (PANEL.iter())
            .map(|p| turn * kurbo::Point::from(*p))
            .map(|p| (p.x, p.y))
            .collect();
        let (d, targets) = document(vec![path(1, &points)]);
        let mut wanted = search(&[SlotKind::Slot]);
        let found = find_slots(&d, &targets, &wanted).unwrap();
        assert_eq!(found.len(), 1);
        assert!((found[0].size_mm - 3.).abs() < 1e-9 && found[0].edges.len() == 2);
        for (width, matches) in [(2.95, 1), (3.1, 1), (3.15, 0), (2.8, 0)] {
            wanted.width_mm = width;
            let found = find_slots(&d, &targets, &wanted).unwrap();
            assert_eq!(found.len(), matches, "{width}");
        }
    }

    #[test]
    fn tabs_widen_outwards_and_a_narrow_part_is_no_tab() {
        // A 3 mm wide tab on top of a 40 mm wide base, and a 3 mm strip.
        let tab = [
            (0., 10.),
            (18., 10.),
            (18., 0.),
            (21., 0.),
            (21., 10.),
            (40., 10.),
            (40., 30.),
            (0., 30.),
        ];
        let strip = hole(2, 100., 0., 3., 60.);
        let (d, targets) = document(vec![path(1, &tab), strip.clone()]);
        let wanted = search(&[SlotKind::Tab]);
        let (next, changed) = resize_slots(&d, &targets, &wanted, 3.4, MovingSide::Both).unwrap();
        assert_eq!(changed, [1]);
        let expected = tab.map(|(x, y)| match x {
            18. => (17.8, y),
            21. => (21.2, y),
            x => (x, y),
        });
        assert_eq!(corners(&next, 0), sorted(&expected));
        assert_eq!(next.shapes[1], strip);
    }

    #[test]
    fn what_does_not_fit_or_match_is_refused() {
        // Two notches with 2 mm between them can't both grow to 6 mm.
        let comb = [
            (0., 0.),
            (10., 0.),
            (10., 8.),
            (13., 8.),
            (13., 0.),
            (15., 0.),
            (15., 8.),
            (18., 8.),
            (18., 0.),
            (30., 0.),
            (30., 20.),
            (0., 20.),
        ];
        let (d, targets) = document(vec![path(1, &comb)]);
        let wanted = search(&[SlotKind::Slot]);
        let resize = |search: &SlotSearch, width| {
            resize_slots(&d, &targets, search, width, MovingSide::Both).map_err(|e| e.to_string())
        };
        assert!(resize(&wanted, 4.).is_ok());
        for (search, width, reason) in [
            (wanted.clone(), 6., "doesn't fit"),
            (wanted.clone(), 0., "more than 0"),
            (search(&[SlotKind::Tab]), 4., "No slot"),
            (
                SlotSearch {
                    width_mm: 9.,
                    ..wanted.clone()
                },
                4.,
                "No slot",
            ),
            (search(&[]), 4., "Choose slots"),
            (
                SlotSearch {
                    tolerance_mm: 3.,
                    ..wanted
                },
                4.,
                "tolerance",
            ),
        ] {
            let error = resize(&search, width).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }
}
