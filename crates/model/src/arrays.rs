//! Grid, circular and path arrays: where each copy of a selection goes.
//!
//! The selection is arrayed as one block around the centre of its world
//! bounds. Each copy is described by a rotation about that centre followed by
//! a translation; the engine duplicates the selection once per copy and
//! applies it, so every object kind and group arrays the same way. The source
//! stays where it is: the array position it already occupies gets no copy.
use crate::{
    composition::{CompositionError, TargetBounds},
    model::{Document, Point, Shape},
    path_ops::world_curves,
};
use kurbo::{ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathEl, PathSeg};
use serde::{Deserialize, Serialize};

/// Most items (source included) one array makes.
pub const MAX_ARRAY_ITEMS: u32 = 500;

/// Angles within this many degrees of a whole turn are the source's own spot.
const SAME_ANGLE: f64 = 1e-9;

/// A path item this close to the source's centre (mm) is the source itself.
const SAME_SPOT_MM: f64 = 1e-3;

/// Offsets smaller than this (mm) are no move.
const SETTLED_MM: f64 = 1e-9;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArrayLayout {
    /// Columns to the right and rows downwards, the source in the top-left cell.
    Grid(GridArray),
    /// Copies around a centre point, clockwise on the canvas for positive angles.
    Circular(CircularArray),
    /// Copies along the line or outline of another shape.
    Path(PathArray),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GridArray {
    #[schemars(range(min = 1, max = MAX_ARRAY_ITEMS))]
    pub columns: u32,
    #[schemars(range(min = 1, max = MAX_ARRAY_ITEMS))]
    pub rows: u32,
    /// Horizontal spacing in mm (Studio default 1).
    pub x_spacing: f64,
    /// Vertical spacing in mm (Studio default 1).
    pub y_spacing: f64,
    /// How the spacing is measured; "between_edges" by default.
    #[serde(default)]
    pub spacing: GridSpacing,
}

impl Default for GridArray {
    /// Studio's defaults: 2 × 2, 1 mm between edges.
    fn default() -> Self {
        Self {
            columns: 2,
            rows: 2,
            x_spacing: 1.,
            y_spacing: 1.,
            spacing: GridSpacing::BetweenEdges,
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum GridSpacing {
    /// The gap between neighbouring copies' edges.
    #[default]
    BetweenEdges,
    /// The distance between neighbouring copies' centres.
    CenterToCenter,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CircularArray {
    /// Centre of the circle in mm. Omitted: the selection's centre moved down
    /// by its diagonal, as Studio suggests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<Point>,
    /// First item's angle in degrees; 0 is the source's own position.
    #[serde(default)]
    pub start_degrees: f64,
    /// Last angle in degrees. A whole turn spreads the items evenly without
    /// doubling the start; a partial arc puts items on both ends.
    #[serde(default = "full_turn")]
    pub end_degrees: f64,
    /// Items on the circle, counting the one at the source's position.
    #[schemars(range(min = 1, max = MAX_ARRAY_ITEMS))]
    pub copies: u32,
    /// Turn each copy with its angle (default), or keep it upright.
    #[serde(default = "yes")]
    pub rotate_copies: bool,
}

impl Default for CircularArray {
    /// Studio's defaults: 0° to 360°, 8 items, rotated.
    fn default() -> Self {
        Self {
            center: None,
            start_degrees: 0.,
            end_degrees: 360.,
            copies: 8,
            rotate_copies: true,
        }
    }
}

/// Copies along a path, each with its centre on it. The source stays where it
/// is. Give either `copies` or `spacing_mm`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathArray {
    /// The id of the path: a shape with one line or outline, not text or an image.
    #[schemars(range(min = 1))]
    pub path: u64,
    /// Items spread evenly over the path. An open path has one at each end; a
    /// closed one starts at its first point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = MAX_ARRAY_ITEMS))]
    pub copies: Option<u32>,
    /// Or as many items as fit this far apart, in mm along the path, from its start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing_mm: Option<f64>,
    /// Turn each copy to follow the path (default), or keep it upright. A copy
    /// keeps the source's angle where the path runs to the right.
    #[serde(default = "yes")]
    pub rotate_copies: bool,
}

fn full_turn() -> f64 {
    360.
}

fn yes() -> bool {
    true
}

/// One copy: rotate by `degrees` about the source centre, then move by `dx`, `dy`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ArrayCopy {
    pub dx: f64,
    pub dy: f64,
    pub degrees: f64,
}

/// The centre of `bounds`.
pub fn bounds_center(bounds: TargetBounds) -> Point {
    Point {
        x: bounds.x + bounds.width / 2.,
        y: bounds.y + bounds.height / 2.,
    }
}

/// Studio's default circle centre: the selection centre moved down by its diagonal.
pub fn default_circle_center(bounds: TargetBounds) -> Point {
    let c = bounds_center(bounds);
    Point {
        x: c.x,
        y: c.y + bounds.width.hypot(bounds.height),
    }
}

/// The angle between neighbouring items of a circular array.
pub fn circular_step(start: f64, end: f64, copies: u32) -> f64 {
    let span = end - start;
    if span.abs() >= 360. - SAME_ANGLE {
        span / f64::from(copies.max(1))
    } else if copies > 1 {
        span / f64::from(copies - 1)
    } else {
        0.
    }
}

fn invalid(message: &str) -> CompositionError {
    CompositionError::validation(message)
}

/// Lengths along a path are this close, in mm.
const LENGTH_ACCURACY: f64 = 1e-7;

/// The items of `array`: where each sits on the path and the path's direction
/// there, in degrees.
fn along_path(
    array: &PathArray,
    document: &Document,
) -> Result<Vec<(kurbo::Point, f64)>, CompositionError> {
    let shape = (document.shapes.iter())
        .find(|shape| shape.id() == array.path)
        .ok_or_else(|| invalid("The array's path doesn't exist"))?;
    let unusable = || invalid("Choose a line or outline as the path, not text or an image");
    if matches!(shape, Shape::Text { .. }) {
        return Err(unusable());
    }
    let path = world_curves(shape).map_err(|_| unusable())?;
    let starts = (path.elements().iter()).filter(|el| matches!(el, PathEl::MoveTo(_)));
    if starts.count() != 1 {
        return Err(invalid("Choose a path with a single line or outline"));
    }
    let closed = path.elements().last() == Some(&PathEl::ClosePath);
    let segments: Vec<_> = path
        .segments()
        .map(|segment| (segment, segment.arclen(LENGTH_ACCURACY)))
        .filter(|(_, length)| *length > LENGTH_ACCURACY)
        .collect();
    let total: f64 = segments.iter().map(|(_, length)| length).sum();
    if !total.is_finite() || segments.is_empty() {
        return Err(invalid("The array's path has no length"));
    }
    let (count, step) = match (array.copies, array.spacing_mm) {
        (Some(copies), None) => {
            if copies == 0 || copies > MAX_ARRAY_ITEMS {
                return Err(invalid("An array along a path makes 1 to 500 items"));
            }
            let gaps = if closed { copies } else { (copies - 1).max(1) };
            (copies, total / f64::from(gaps))
        }
        (None, Some(spacing)) => {
            if !spacing.is_finite() || spacing <= 0. {
                return Err(invalid("The spacing along a path must be more than 0 mm"));
            }
            // Closed, the gap from the last item back to the first is at least
            // as long, give or take what rounding a length costs.
            let slack = if closed { 1e-3 * spacing } else { 1e-6 };
            let gaps = (total + slack) / spacing;
            if gaps >= f64::from(MAX_ARRAY_ITEMS) {
                return Err(invalid(
                    "An array makes at most 500 items; use a larger spacing",
                ));
            }
            let items = gaps as u32 + u32::from(!closed);
            (items.max(1), spacing)
        }
        _ => {
            return Err(invalid(
                "Give the number of copies or their spacing along the path",
            ));
        }
    };
    let mut segment = 0;
    let mut before = 0.;
    Ok((0..count)
        .map(|k| {
            let at = f64::from(k) * step;
            // On a corner, follow the segment that leaves it.
            while segment + 1 < segments.len()
                && at >= before + segments[segment].1 - LENGTH_ACCURACY
            {
                before += segments[segment].1;
                segment += 1;
            }
            let (curve, length) = segments[segment];
            let t = curve.inv_arclen((at - before).clamp(0., length), LENGTH_ACCURACY);
            (curve.eval(t), direction(curve, t).to_degrees())
        })
        .collect())
}

/// The direction of `curve` at `t`, also where a handle lies on its node.
fn direction(curve: PathSeg, t: f64) -> f64 {
    let near = |t: f64| {
        let step = if t < 0.5 { 1e-4 } else { -1e-4 };
        (curve.eval(t + step) - curve.eval(t)) * step.signum()
    };
    let tangent = match curve {
        PathSeg::Line(line) => line.p1 - line.p0,
        PathSeg::Quad(quad) => quad.deriv().eval(t).to_vec2(),
        PathSeg::Cubic(cubic) => cubic.deriv().eval(t).to_vec2(),
    };
    if tangent.hypot() > 1e-6 {
        tangent.atan2()
    } else {
        near(t).atan2()
    }
}

/// Whether copies can follow shape `id`.
pub fn is_array_path(document: &Document, id: u64) -> bool {
    let array = PathArray {
        path: id,
        copies: Some(1),
        spacing_mm: None,
        rotate_copies: true,
    };
    along_path(&array, document).is_ok()
}

/// The copies `layout` makes of a selection of `document` with world
/// `bounds`, without the source.
pub fn array_copies(
    layout: &ArrayLayout,
    bounds: TargetBounds,
    document: &Document,
) -> Result<Vec<ArrayCopy>, CompositionError> {
    if ![bounds.x, bounds.y, bounds.width, bounds.height]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(invalid("The selection has no measurable size"));
    }
    let copies: Vec<_> = match *layout {
        ArrayLayout::Grid(grid) => {
            if grid.columns == 0 || grid.rows == 0 {
                return Err(invalid("A grid array needs at least one column and row"));
            }
            if u64::from(grid.columns) * u64::from(grid.rows) > u64::from(MAX_ARRAY_ITEMS) {
                return Err(invalid("An array makes at most 500 items"));
            }
            if !grid.x_spacing.is_finite() || !grid.y_spacing.is_finite() {
                return Err(invalid("Array spacing must be finite"));
            }
            let (step_x, step_y) = match grid.spacing {
                GridSpacing::BetweenEdges => (
                    bounds.width + grid.x_spacing,
                    bounds.height + grid.y_spacing,
                ),
                GridSpacing::CenterToCenter => (grid.x_spacing, grid.y_spacing),
            };
            (0..grid.rows)
                .flat_map(|row| (0..grid.columns).map(move |column| (column, row)))
                .skip(1)
                .map(|(column, row)| ArrayCopy {
                    dx: f64::from(column) * step_x,
                    dy: f64::from(row) * step_y,
                    degrees: 0.,
                })
                .collect()
        }
        ArrayLayout::Circular(circle) => {
            if circle.copies == 0 || circle.copies > MAX_ARRAY_ITEMS {
                return Err(invalid("A circular array makes 1 to 500 items"));
            }
            let center = circle
                .center
                .unwrap_or_else(|| default_circle_center(bounds));
            if ![center.x, center.y, circle.start_degrees, circle.end_degrees]
                .iter()
                .all(|v| v.is_finite())
            {
                return Err(invalid("Array centre and angles must be finite"));
            }
            let step = circular_step(circle.start_degrees, circle.end_degrees, circle.copies);
            let source = bounds_center(bounds);
            let (rx, ry) = (source.x - center.x, source.y - center.y);
            (0..circle.copies)
                .map(|k| circle.start_degrees + f64::from(k) * step)
                .filter(|angle| {
                    let turn = angle.rem_euclid(360.);
                    turn > SAME_ANGLE && turn < 360. - SAME_ANGLE
                })
                .map(|angle| {
                    let (sin, cos) = angle.to_radians().sin_cos();
                    ArrayCopy {
                        dx: rx * cos - ry * sin - rx,
                        dy: rx * sin + ry * cos - ry,
                        degrees: if circle.rotate_copies { angle } else { 0. },
                    }
                })
                .collect()
        }
        ArrayLayout::Path(array) => {
            let source = bounds_center(bounds);
            along_path(&array, document)?
                .into_iter()
                .map(|(at, degrees)| ArrayCopy {
                    dx: at.x - source.x,
                    dy: at.y - source.y,
                    degrees: if array.rotate_copies { degrees } else { 0. },
                })
                // The source already sits there.
                .filter(|copy| copy.dx.hypot(copy.dy) > SAME_SPOT_MM)
                .collect()
        }
    };
    if copies
        .iter()
        .any(|c| !c.dx.is_finite() || !c.dy.is_finite())
    {
        return Err(invalid("Array positions must be finite"));
    }
    // Rounding in sin and cos leaves specks where a copy lines up with the
    // source; a speck too small to move a coordinate would be refused.
    let settle = |v: f64| if v.abs() < SETTLED_MM { 0. } else { v };
    Ok(copies
        .into_iter()
        .map(|c| ArrayCopy {
            dx: settle(c.dx),
            dy: settle(c.dy),
            ..c
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: TargetBounds = TargetBounds {
        x: 10.,
        y: 20.,
        width: 30.,
        height: 40.,
    };

    fn array_copies(
        layout: &ArrayLayout,
        bounds: TargetBounds,
    ) -> Result<Vec<ArrayCopy>, CompositionError> {
        super::array_copies(layout, bounds, &Document::default())
    }

    /// Where the copies along `shape` go: centre and angle.
    fn along(shape: Shape, spread: serde_json::Value) -> Result<Vec<[f64; 3]>, String> {
        let mut layout = serde_json::json!({"kind": "path", "path": shape.id()});
        for (key, value) in spread.as_object().unwrap() {
            layout[key] = value.clone();
        }
        let mut document = Document::default();
        document.shapes.push(shape);
        super::array_copies(&serde_json::from_value(layout).unwrap(), B, &document)
            .map(|copies| {
                (copies.iter())
                    .map(|c| [25. + c.dx, 40. + c.dy, c.degrees])
                    .collect()
            })
            .map_err(|error| error.to_string())
    }

    fn assert_items(items: &[[f64; 3]], expected: &[[f64; 3]]) {
        assert_eq!(items.len(), expected.len(), "{items:?}");
        for (a, b) in items.iter().zip(expected) {
            assert!(
                a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3),
                "{a:?} {b:?}"
            );
        }
    }

    /// 60 mm right from `start`, then 40 mm down.
    fn elbow(start: Point) -> Shape {
        let Point { x, y } = start;
        Shape::Path {
            id: 7,
            points: vec![
                start,
                Point { x: x + 60., y },
                Point {
                    x: x + 60.,
                    y: y + 40.,
                },
            ],
            transform: Default::default(),
        }
    }
    const START: Point = Point { x: 100., y: 100. };

    fn circle() -> Shape {
        Shape::Ellipse {
            id: 7,
            radius_x: 20.,
            radius_y: 20.,
            transform: crate::curves::CurveTransform {
                translate_x: 100.,
                translate_y: 100.,
                ..Default::default()
            },
        }
    }

    #[test]
    fn copies_spread_over_an_open_path_from_end_to_end() {
        assert_items(
            &along(elbow(START), serde_json::json!({"copies": 6})).unwrap(),
            &[
                [100., 100., 0.],
                [120., 100., 0.],
                [140., 100., 0.],
                // On the corner, along the side that leaves it.
                [160., 100., 90.],
                [160., 120., 90.],
                [160., 140., 90.],
            ],
        );
        // 100 mm hold three gaps of 30 mm; the rest stays free at the end.
        let upright = serde_json::json!({"spacing_mm": 30, "rotate_copies": false});
        assert_items(
            &along(elbow(START), upright).unwrap(),
            &[
                [100., 100., 0.],
                [130., 100., 0.],
                [160., 100., 0.],
                [160., 130., 0.],
            ],
        );
        // A copy that lands on the end is kept.
        let halves = serde_json::json!({"spacing_mm": 50});
        assert_eq!(along(elbow(START), halves).unwrap().len(), 3);
        let one = serde_json::json!({"copies": 1});
        assert_items(&along(elbow(START), one).unwrap(), &[[100., 100., 0.]]);
    }

    #[test]
    fn copies_go_once_round_a_closed_path() {
        let eighth = 40. * std::f64::consts::PI / 8.;
        for spread in [
            serde_json::json!({"copies": 8}),
            serde_json::json!({ "spacing_mm": eighth }),
        ] {
            let items = along(circle(), spread).unwrap();
            assert_eq!(items.len(), 8);
            for (i, [x, y, degrees]) in items.iter().enumerate() {
                let (rx, ry) = (x - 100., y - 100.);
                assert!((rx.hypot(ry) - 20.).abs() < 0.02);
                // Turned to the tangent, an eighth of the way to the next.
                let (sin, cos) = degrees.to_radians().sin_cos();
                assert!((rx * cos + ry * sin).abs() < 0.05);
                let [nx, ny, _] = items[(i + 1) % 8];
                let chord = 40. * 22.5_f64.to_radians().sin();
                assert!(((nx - x).hypot(ny - y) - chord).abs() < 0.05);
            }
        }
    }

    #[test]
    fn a_source_on_the_path_is_not_doubled() {
        let from_source = elbow(Point { x: 25., y: 40. });
        let items = along(from_source, serde_json::json!({"copies": 4})).unwrap();
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn path_arrays_refuse_what_they_cannot_follow_or_count() {
        for (spread, reason) in [
            (serde_json::json!({}), "number of copies or their spacing"),
            (
                serde_json::json!({"copies": 3, "spacing_mm": 3}),
                "number of copies or their spacing",
            ),
            (serde_json::json!({"copies": 0}), "1 to 500"),
            (serde_json::json!({"copies": 501}), "1 to 500"),
            (serde_json::json!({"spacing_mm": 0}), "more than 0"),
            (serde_json::json!({"spacing_mm": -4}), "more than 0"),
            (serde_json::json!({"spacing_mm": 0.1}), "larger spacing"),
        ] {
            let error = along(elbow(START), spread).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        let mut document = Document::default();
        assert!(!is_array_path(&document, 7));
        document.shapes.push(circle());
        assert!(is_array_path(&document, 7));
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn offsets(copies: &[ArrayCopy]) -> Vec<(f64, f64)> {
        copies.iter().map(|c| (c.dx, c.dy)).collect()
    }

    #[test]
    fn grid_spaces_between_edges_or_centres_and_skips_the_source_cell() {
        let grid = GridArray {
            columns: 3,
            ..GridArray::default()
        };
        let copies = array_copies(&ArrayLayout::Grid(grid), B).unwrap();
        assert_eq!(
            offsets(&copies),
            [(31., 0.), (62., 0.), (0., 41.), (31., 41.), (62., 41.)]
        );
        assert!(copies.iter().all(|c| c.degrees == 0.));
        let centres = GridArray {
            spacing: GridSpacing::CenterToCenter,
            x_spacing: 50.,
            y_spacing: -45.,
            ..GridArray::default()
        };
        assert_eq!(
            offsets(&array_copies(&ArrayLayout::Grid(centres), B).unwrap()),
            [(50., 0.), (0., -45.), (50., -45.)]
        );
        let single = GridArray {
            columns: 1,
            rows: 1,
            ..GridArray::default()
        };
        assert!(
            array_copies(&ArrayLayout::Grid(single), B)
                .unwrap()
                .is_empty()
        );
        for bad in [
            GridArray {
                columns: 0,
                ..GridArray::default()
            },
            GridArray {
                columns: 30,
                rows: 30,
                ..GridArray::default()
            },
            GridArray {
                x_spacing: f64::NAN,
                ..GridArray::default()
            },
        ] {
            assert!(array_copies(&ArrayLayout::Grid(bad), B).is_err());
        }
    }

    #[test]
    fn circle_defaults_put_eight_items_round_a_centre_one_diagonal_below() {
        let center = default_circle_center(B);
        assert_eq!((center.x, center.y), (25., 90.));
        let copies = array_copies(&ArrayLayout::Circular(CircularArray::default()), B).unwrap();
        // Seven new copies; the source is the eighth item.
        assert_eq!(copies.len(), 7);
        assert!(near(circular_step(0., 360., 8), 45.));
        // A quarter turn clockwise moves the top item to the right of the centre.
        let quarter = copies[1];
        assert!(near(quarter.degrees, 90.));
        assert!(near(25. + quarter.dx, 75.) && near(40. + quarter.dy, 90.));
        // Half a turn puts it straight below the centre.
        let half = copies[3];
        assert!(near(half.dx, 0.) && near(40. + half.dy, 140.));
    }

    #[test]
    fn upright_copies_move_without_turning() {
        let circle = CircularArray {
            center: Some(Point {
                x: 25.,
                y: 40. + 50.,
            }),
            copies: 4,
            rotate_copies: false,
            ..CircularArray::default()
        };
        let copies = array_copies(&ArrayLayout::Circular(circle), B).unwrap();
        assert_eq!(copies.len(), 3);
        assert!(copies.iter().all(|c| c.degrees == 0.));
        assert!(near(copies[0].dx, 50.) && near(copies[0].dy, 50.));
    }

    #[test]
    fn partial_arcs_include_both_ends_and_offset_starts_keep_every_item() {
        let arc = CircularArray {
            end_degrees: 90.,
            copies: 4,
            ..CircularArray::default()
        };
        assert!(near(circular_step(0., 90., 4), 30.));
        let degrees: Vec<_> = array_copies(&ArrayLayout::Circular(arc), B)
            .unwrap()
            .iter()
            .map(|c| c.degrees)
            .collect();
        assert_eq!(degrees.len(), 3);
        assert!(near(degrees[0], 30.) && near(degrees[1], 60.) && near(degrees[2], 90.));
        let offset = CircularArray {
            start_degrees: 10.,
            end_degrees: 100.,
            copies: 4,
            ..CircularArray::default()
        };
        let copies = array_copies(&ArrayLayout::Circular(offset), B).unwrap();
        assert_eq!(copies.len(), 4);
        assert!(near(copies[0].degrees, 10.) && near(copies[3].degrees, 100.));
        // A whole turn the other way still skips the source's spot.
        let back = CircularArray {
            end_degrees: -360.,
            copies: 4,
            ..CircularArray::default()
        };
        let copies = array_copies(&ArrayLayout::Circular(back), B).unwrap();
        assert_eq!(copies.len(), 3);
        assert!(near(copies[0].degrees, -90.));
        let none = CircularArray {
            copies: 0,
            ..CircularArray::default()
        };
        assert!(array_copies(&ArrayLayout::Circular(none), B).is_err());
    }

    #[test]
    fn layouts_round_trip_with_defaults() {
        let layout: ArrayLayout =
            serde_json::from_value(serde_json::json!({"kind":"circular","copies":8})).unwrap();
        assert_eq!(layout, ArrayLayout::Circular(CircularArray::default()));
        let layout: ArrayLayout = serde_json::from_value(serde_json::json!({
            "kind":"grid","columns":2,"rows":2,"x_spacing":1,"y_spacing":1
        }))
        .unwrap();
        assert_eq!(layout, ArrayLayout::Grid(GridArray::default()));
    }
}
