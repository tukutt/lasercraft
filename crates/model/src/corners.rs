//! Rectangle corner shapes: round, inverted round and chamfer.
//!
//! The radius and style stay parameters of the rectangle, so they remain
//! editable; every consumer takes the outline from [`rectangle_geometry`].
use crate::composition::{CompositionError, SelectionTarget, resolve_targets};
use crate::curves::{CurveError, CurveGeometry, CurveSegment};
use crate::model::{Document, Point, RectangleReflection, Shape};
use serde::{Deserialize, Serialize};
use std::f64::consts::FRAC_PI_2;

/// How each corner of a rectangle is cut.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CornerStyle {
    /// A convex quarter circle.
    #[default]
    Round,
    /// A concave quarter circle centred on the corner.
    InvertedRound,
    /// A straight cut across the corner.
    Chamfer,
}

/// The corners of a rectangle: a radius in millimetres and a style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RectangleCorners {
    /// Corner radius in mm; 0 keeps sharp corners. The outline uses at most half
    /// the shorter side.
    #[schemars(range(min = 0, max = 150))]
    pub radius: f64,
    #[serde(default)]
    pub style: CornerStyle,
    /// Corners the radius leaves sharp, not all four: top left, top right,
    /// bottom right and bottom left of the rectangle before it is mirrored or
    /// turned.
    #[serde(default, skip_serializing_if = "none_sharp")]
    pub keep_sharp: [bool; 4],
}

fn none_sharp(keep_sharp: &[bool; 4]) -> bool {
    *keep_sharp == [false; 4]
}

/// A corner of a rectangle as it lies on the bed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BedCorner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl BedCorner {
    /// Clockwise on the bed.
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomRight,
        Self::BottomLeft,
    ];

    /// Where this corner of `rectangle` is in [`RectangleCorners::keep_sharp`].
    pub fn index_in(self, rectangle: &Shape) -> Option<usize> {
        let world = rectangle.world_rectangle_corners().ok()?;
        let reach = |i: &usize| world[*i].x + world[*i].y;
        let top_left = (0..4).min_by(|a, b| reach(a).total_cmp(&reach(b)))?;
        // Its own order runs the other way round when it is mirrored.
        let (a, b, c) = (world[0], world[1], world[2]);
        let clockwise = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x) > 0.;
        let steps = self as usize;
        Some((top_left + if clockwise { steps } else { 4 - steps }) % 4)
    }
}

impl RectangleCorners {
    pub fn is_sharp(&self) -> bool {
        self.radius == 0.0
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.keep_sharp == [true; 4] {
            Err("Choose at least one corner, or set the radius to 0")
        } else if self.radius.is_finite() && self.radius >= 0.0 {
            Ok(())
        } else {
            Err("Corner radius must be finite and not negative")
        }
    }
    /// The radius the outline uses: at most half the shorter side.
    pub fn effective_radius(&self, width: f64, height: f64) -> f64 {
        self.radius.min(width.min(height) / 2.0).max(0.0)
    }
}

/// The largest radius every targeted rectangle can take: half the shorter side
/// of the narrowest. `None` without a rectangle.
pub fn largest_radius(document: &Document, targets: &[SelectionTarget]) -> Option<f64> {
    let ids = resolve_targets(document, targets).ok()?;
    (document.shapes.iter())
        .filter_map(|shape| match shape {
            Shape::Rectangle {
                id, width, height, ..
            } if ids.contains(id) => Some(width.min(*height) / 2.),
            _ => None,
        })
        .reduce(f64::min)
}

/// The document with the corners of every targeted rectangle set to `radius`
/// (clamped to half its shorter side) and `style`, on the corners `only`
/// names, the others left sharp. Each rectangle keeps its own style and
/// choice of corners when these are None. Refuses targets that hold no
/// rectangle.
pub fn set_corners(
    document: &Document,
    targets: &[SelectionTarget],
    radius: f64,
    style: Option<CornerStyle>,
    only: Option<&[BedCorner]>,
) -> Result<Document, CompositionError> {
    let probe = RectangleCorners {
        radius,
        keep_sharp: [only.is_some_and(<[_]>::is_empty); 4],
        ..Default::default()
    };
    probe.validate().map_err(CompositionError::validation)?;
    let ids = resolve_targets(document, targets)?;
    let mut next = document.clone();
    let mut found = false;
    for shape in next.shapes.iter_mut().filter(|s| ids.contains(&s.id())) {
        let chosen = only.map(|only| {
            let mut keep_sharp = [true; 4];
            for index in only.iter().filter_map(|corner| corner.index_in(shape)) {
                keep_sharp[index] = false;
            }
            keep_sharp
        });
        if let Shape::Rectangle {
            width,
            height,
            corners,
            ..
        } = shape
        {
            found = true;
            *corners = RectangleCorners {
                radius: probe.effective_radius(*width, *height),
                style: style.unwrap_or(corners.style),
                // A sharp rectangle has no corners to choose from.
                keep_sharp: if radius == 0. {
                    [false; 4]
                } else {
                    chosen.unwrap_or(corners.keep_sharp)
                },
            };
        }
    }
    if !found {
        return Err(CompositionError::validation(
            "Corner radius applies to rectangles only",
        ));
    }
    Ok(next)
}

fn add(a: Point, b: Point, scale: f64) -> Point {
    Point {
        x: b.x.mul_add(scale, a.x),
        y: b.y.mul_add(scale, a.y),
    }
}
fn direction(from: Point, to: Point) -> Point {
    let length = (to.x - from.x).hypot(to.y - from.y);
    Point {
        x: (to.x - from.x) / length,
        y: (to.y - from.y) / length,
    }
}

/// The local closed outline of a rectangle with shaped corners, starting on
/// the edge after the retained start corner and keeping its winding.
pub fn rectangle_geometry(
    reflection: RectangleReflection,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    corners: RectangleCorners,
) -> Result<CurveGeometry, CurveError> {
    if ![x, y, width, height].into_iter().all(f64::is_finite)
        || width <= 0.0
        || height <= 0.0
        || corners.validate().is_err()
    {
        return Err(CurveError::InvalidGeometry);
    }
    let c = reflection.corners(x, y, x + width, y + height);
    let radius = corners.effective_radius(width, height);
    let radii = corners
        .keep_sharp
        .map(|sharp| if sharp { 0. } else { radius });
    let start = add(c[0], direction(c[0], c[1]), radii[0]);
    let mut segments = Vec::with_capacity(8);
    let mut current = start;
    for i in 1..=4 {
        let (corner, r) = (c[i % 4], radii[i % 4]);
        let u_in = direction(c[i - 1], corner);
        let u_out = direction(corner, c[(i + 1) % 4]);
        let edge_end = add(corner, u_in, -r);
        if (edge_end.x - current.x).hypot(edge_end.y - current.y) > 1e-12 {
            segments.push(CurveSegment::Line { to: edge_end });
        }
        let to = if i == 4 { start } else { add(corner, u_out, r) };
        if r == 0.0 {
            current = to;
            continue;
        }
        // +1 when the outline turns towards +y (clockwise on screen).
        let turn = (u_in.x * u_out.y - u_in.y * u_out.x).signum();
        let axis_u = Point { x: r, y: 0.0 };
        let axis_v = Point { x: 0.0, y: r };
        segments.push(match corners.style {
            CornerStyle::Chamfer => CurveSegment::Line { to },
            CornerStyle::Round => CurveSegment::Arc {
                center: add(edge_end, u_out, r),
                axis_u,
                axis_v,
                start_angle: (-u_out.y).atan2(-u_out.x),
                sweep_angle: turn * FRAC_PI_2,
                to,
            },
            CornerStyle::InvertedRound => CurveSegment::Arc {
                center: corner,
                axis_u,
                axis_v,
                start_angle: (-u_in.y).atan2(-u_in.x),
                sweep_angle: -turn * FRAC_PI_2,
                to,
            },
        });
        current = to;
    }
    let geometry = CurveGeometry { start, segments };
    geometry.validate()?;
    Ok(geometry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::{CurveTransform, processing_polyline};

    fn area(style: CornerStyle, radius: f64, reflection: RectangleReflection) -> f64 {
        let geometry = rectangle_geometry(
            reflection,
            10.0,
            20.0,
            40.0,
            30.0,
            RectangleCorners {
                radius,
                style,
                ..Default::default()
            },
        )
        .unwrap();
        let points = processing_polyline(&geometry, CurveTransform::default())
            .unwrap()
            .points_mm;
        assert_eq!(points.first(), points.last());
        points
            .windows(2)
            .map(|p| p[0].x * p[1].y - p[1].x * p[0].y)
            .sum::<f64>()
            / 2.0
    }

    #[test]
    fn corner_styles_cut_the_expected_area() {
        let box_area = 40.0 * 30.0;
        let quarter = (4.0 - std::f64::consts::PI) * 25.0; // four r=5 corners: (4 - π) r²
        let cases = [
            (CornerStyle::Round, box_area - quarter),
            (CornerStyle::Chamfer, box_area - 2.0 * 25.0),
            (
                CornerStyle::InvertedRound,
                box_area - std::f64::consts::PI * 25.0,
            ),
        ];
        for (style, expected) in cases {
            let a = area(style, 5.0, RectangleReflection::default());
            assert!((a - expected).abs() < 1e-3, "{style:?}: {a} vs {expected}");
            // A reflected rectangle winds the other way with the same outline.
            let b = area(style, 5.0, RectangleReflection { x: true, y: false });
            assert!((b + expected).abs() < 1e-3, "{style:?} reflected: {b}");
        }
        assert_eq!(area(CornerStyle::Round, 0.0, Default::default()), box_area);
    }

    /// The corner cut off is where it was asked for on the bed, whichever way
    /// the rectangle is turned or mirrored.
    #[test]
    fn corners_are_chosen_one_by_one_as_they_lie_on_the_bed() {
        use kurbo::{ParamCurveMoments, Shape as _};
        for (turn, mirrored) in [
            (0., false),
            (0., true),
            (90., false),
            (90., true),
            (-100., false),
        ] {
            let mut document = Document::default();
            document.shapes.push(Shape::Rectangle {
                id: 1,
                reflection: RectangleReflection {
                    x: mirrored,
                    y: false,
                },
                corners: Default::default(),
                x: -20.,
                y: -15.,
                width: 40.,
                height: 30.,
                transform: CurveTransform::from_affine(
                    kurbo::Affine::rotate(f64::to_radians(turn))
                        .then_translate((100., 100.).into()),
                )
                .unwrap(),
            });
            let targets = [SelectionTarget::Shape { id: 1 }];
            for (corner, x, y) in [
                (BedCorner::TopLeft, -1., -1.),
                (BedCorner::TopRight, 1., -1.),
                (BedCorner::BottomRight, 1., 1.),
                (BedCorner::BottomLeft, -1., 1.),
            ] {
                let chamfer = Some(CornerStyle::Chamfer);
                let next = set_corners(&document, &targets, 5., chamfer, Some(&[corner])).unwrap();
                let path = crate::path_ops::world_path(&next.shapes[0]).unwrap();
                assert!((path.area().abs() - (1200. - 12.5)).abs() < 1e-6);
                // The outline's middle moved away from the corner cut off.
                let moments = path.moments();
                let (dx, dy) = (
                    moments.moment_x / path.area() - 100.,
                    moments.moment_y / path.area() - 100.,
                );
                assert!(dx * x < 0. && dy * y < 0., "{corner:?} {turn} {mirrored}");
                // Another radius keeps the choice; 0 drops it.
                let again = set_corners(&next, &targets, 4., None, None).unwrap();
                let kept = |d: &Document| match &d.shapes[0] {
                    Shape::Rectangle { corners, .. } => corners.keep_sharp,
                    _ => unreachable!(),
                };
                assert_eq!(kept(&again), kept(&next));
                let sharp = set_corners(&next, &targets, 0., None, None).unwrap();
                assert_eq!(kept(&sharp), [false; 4]);
            }
            let none = set_corners(&document, &targets, 5., None, Some(&[])).unwrap_err();
            assert!(none.to_string().contains("at least one corner"), "{none}");
        }
    }

    #[test]
    fn radius_is_clamped_to_half_the_shorter_side() {
        let full = area(CornerStyle::Round, 15.0, Default::default());
        assert_eq!(area(CornerStyle::Round, 90.0, Default::default()), full);
        let expected = 40.0 * 30.0 - (4.0 - std::f64::consts::PI) * 225.0;
        assert!((full - expected).abs() < 1e-2, "{full} vs {expected}");
        let corners = RectangleCorners {
            radius: 90.0,
            style: CornerStyle::Round,
            ..Default::default()
        };
        assert_eq!(corners.effective_radius(40.0, 30.0), 15.0);
        assert!(
            RectangleCorners {
                radius: -1.0,
                ..corners
            }
            .validate()
            .is_err()
        );
    }
}
