//! Stencil bridges: strips left uncut that hold the middles of letters such
//! as O and A, and of any closed shape with holes, once it is cut out.
use crate::compound::CompoundOutline;
use crate::curves::{CurveError, CurveTransform};
use crate::path_ops::{BooleanOperation, combine, outline_path};
use kurbo::{Affine, BezPath, Line, Point, Rect, Shape as _};

/// The widest bridge, in millimetres.
pub const MAX_BRIDGE_MM: f64 = 25.4;

/// Bridges reach this far past both edges they join, in millimetres.
const REACH_MM: f64 = 0.01;

/// Lines across a bridge along which its ends are looked for.
const PROBES: i32 = 8;

/// `path` (filled nonzero) with a bridge `width` mm wide on both sides of
/// every hole, running at `degrees` clockwise from pointing right, so that
/// nothing inside comes loose. `None` when the shape has no holes.
pub fn bridged(
    path: &BezPath,
    width: f64,
    degrees: f64,
) -> Result<Option<CompoundOutline>, CurveError> {
    if !(width > 0. && width <= MAX_BRIDGE_MM && degrees.is_finite()) {
        return Err(CurveError::InvalidGeometry);
    }
    // Turned so that the bridges run level.
    let turn = Affine::rotate(-degrees.to_radians());
    let whole = contours(&one(combine(&[turn * path], BooleanOperation::Union)?)?)?;
    let mut parts = vec![whole.iter().flat_map(|c| c.elements().to_vec()).collect()];
    for hole in holes(&whole) {
        parts.extend(bridges(&whole, hole, width));
    }
    if parts.len() == 1 {
        return Ok(None);
    }
    let result = one(combine(&parts, BooleanOperation::Subtract)?)?;
    if !holes(&contours(&result)?).is_empty() {
        return Err(CurveError::InvalidGeometry);
    }
    let back = CurveTransform::from_affine(turn.inverse())?;
    let path = outline_path(&result, back)?;
    Ok(Some(CompoundOutline {
        contours: crate::path_ops::path_contours(&path)?,
    }))
}

fn one(outlines: Vec<CompoundOutline>) -> Result<CompoundOutline, CurveError> {
    outlines
        .into_iter()
        .next()
        .ok_or(CurveError::InvalidGeometry)
}

fn contours(outline: &CompoundOutline) -> Result<Vec<BezPath>, CurveError> {
    if outline.contours.is_empty() {
        return Ok(Vec::new());
    }
    let path = outline_path(outline, CurveTransform::default())?;
    Ok(crate::path_edit::subpaths(&[path]))
}

/// The contours around empty space: they wind the other way from the largest
/// one, which is always an outside.
fn holes(contours: &[BezPath]) -> Vec<&BezPath> {
    let areas: Vec<f64> = contours.iter().map(|c| c.area()).collect();
    let Some(outside) = areas
        .iter()
        .copied()
        .max_by(|a, b| a.abs().total_cmp(&b.abs()))
    else {
        return Vec::new();
    };
    (contours.iter().zip(&areas))
        .filter(|(_, area)| **area * outside < 0.)
        .map(|(contour, _)| contour)
        .collect()
}

/// Where the level line at `y` crosses `contours`, from left to right.
fn crossings<'a>(contours: impl IntoIterator<Item = &'a BezPath>, y: f64) -> Vec<f64> {
    let mut out = Vec::new();
    for contour in contours {
        let b = contour.bounding_box();
        if y < b.y0 || y > b.y1 {
            continue;
        }
        let line = Line::new(Point::new(b.x0 - 1., y), Point::new(b.x1 + 1., y));
        out.extend(
            contour
                .segments()
                .flat_map(|s| s.intersect_line(line))
                .map(|hit| line.p0.x + (line.p1.x - line.p0.x) * hit.line_t),
        );
    }
    out.sort_by(f64::total_cmp);
    out
}

/// The two level strips that join what is inside `hole` to what is beyond the
/// material around it.
fn bridges(whole: &[BezPath], hole: &BezPath, width: f64) -> Vec<BezPath> {
    let middle = hole.bounding_box().center().y;
    let (mut left, mut right) = (None::<(f64, f64)>, None::<(f64, f64)>);
    let widen = |span: &mut Option<(f64, f64)>, a: f64, b: f64| {
        *span = Some(span.map_or((a, b), |(from, to)| (from.min(a), to.max(b))));
    };
    for probe in -PROBES..=PROBES {
        let y = middle + width / 2. * f64::from(probe) / f64::from(PROBES);
        let inside = crossings([hole], y);
        let (Some(&first), Some(&last)) = (inside.first(), inside.last()) else {
            continue;
        };
        let all = crossings(whole, y);
        if let Some(&edge) = all.iter().rev().find(|x| **x < first - 1e-6) {
            widen(&mut left, edge, first);
        }
        if let Some(&edge) = all.iter().find(|x| **x > last + 1e-6) {
            widen(&mut right, last, edge);
        }
    }
    [left, right]
        .into_iter()
        .flatten()
        .map(|(from, to)| {
            Rect::new(
                from - REACH_MM,
                middle - width / 2.,
                to + REACH_MM,
                middle + width / 2.,
            )
            .to_path(1e-3)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Circle;

    fn ring(outer: f64, inner: f64) -> BezPath {
        let mut path = Circle::new((100., 100.), outer).to_path(1e-4);
        path.extend(
            Circle::new((100., 100.), inner)
                .to_path(1e-4)
                .reverse_subpaths(),
        );
        path
    }
    fn area(outline: &CompoundOutline) -> f64 {
        contours(outline)
            .unwrap()
            .iter()
            .map(|c| c.area())
            .sum::<f64>()
            .abs()
    }

    #[test]
    fn a_ring_gets_two_bridges_in_the_chosen_direction() {
        let full = std::f64::consts::PI * (400. - 100.);
        for (degrees, held) in [
            (0., (115., 100.)),
            (90., (100., 85.)),
            (45., (110.6, 110.6)),
        ] {
            let outline = bridged(&ring(20., 10.), 2., degrees).unwrap().unwrap();
            // Two separate halves and nothing loose between them.
            assert_eq!(outline.contours.len(), 2, "{degrees}");
            // Each bridge is about 10 mm long and 2 mm wide.
            assert!(
                (full - area(&outline) - 40.).abs() < 0.2,
                "{}",
                area(&outline)
            );
            let path = outline_path(&outline, CurveTransform::default()).unwrap();
            assert_eq!(path.winding(held.into()), 0, "bridge at {degrees}");
            assert_ne!(
                path.winding((100. + 15. * 0.5, 100. + 15. * 0.866).into()),
                0
            );
        }
    }

    #[test]
    fn every_middle_is_held_when_holes_nest_or_line_up() {
        // Two counters, as in B, and a ring inside a ring.
        let mut letter = Rect::new(0., 0., 30., 50.).to_path(1e-3);
        for top in [8., 28.] {
            let counter = Rect::new(8., top, 22., top + 14.).to_path(1e-3);
            letter.extend(counter.reverse_subpaths());
        }
        let mut target = ring(40., 30.);
        target.extend(ring(20., 10.));
        for path in [letter, target] {
            for degrees in [0., 30., 90., 135.] {
                let outline = bridged(&path, 1.5, degrees).unwrap().unwrap();
                assert!(holes(&contours(&outline).unwrap()).is_empty(), "{degrees}");
                assert!(area(&outline) > 0.7 * path.area().abs());
            }
        }
    }

    #[test]
    fn a_shape_without_holes_needs_none_and_bad_widths_are_refused() {
        let square = Rect::new(0., 0., 10., 10.).to_path(1e-3);
        assert!(bridged(&square, 1., 0.).unwrap().is_none());
        for width in [0., -1., 30., f64::NAN] {
            assert!(bridged(&ring(20., 10.), width, 0.).is_err());
        }
        // Wider than the hole still holds the middle.
        let wide = bridged(&ring(20., 2.), 10., 0.).unwrap().unwrap();
        assert_eq!(wide.contours.len(), 2);
    }
}
