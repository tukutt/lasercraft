//! Rounding and bevelling the corners of node contours, whatever lines and
//! curves meet there.
use super::*;
use kurbo::{ParamCurveArclen, ParamCurveDeriv, Vec2};

/// Arrival and departure within this angle (radians, about 1°) are smooth.
const SMOOTH_ANGLE: f64 = 0.02;
/// Steps along a side when looking for where a rounding touches it.
const STEPS: usize = 256;
const ACCURACY: f64 = 1e-7;
/// A rounding is this close to a true arc, in mm: one curve up to a 10 mm radius.
const ARC_MM: f64 = 0.003;

/// How `PathEdit::CutCorners` cuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CornerCut {
    /// An arc of `size_mm` radius that touches both sides.
    Round,
    /// A straight line between the points `size_mm` along each side.
    Bevel,
}

/// The direction a segment leaves its start in, also where a handle lies on
/// its node.
fn departure(segment: PathSeg) -> Option<Vec2> {
    let cubic = segment.to_cubic();
    [cubic.p1, cubic.p2, cubic.p3]
        .into_iter()
        .map(|p| p - cubic.p0)
        .find(|v| v.hypot() > 1e-9)
        .map(Vec2::normalize)
}

fn direction_at(segment: PathSeg, t: f64) -> Vec2 {
    let v = match segment {
        PathSeg::Line(s) => s.deriv().eval(t).to_vec2(),
        PathSeg::Quad(s) => s.deriv().eval(t).to_vec2(),
        PathSeg::Cubic(s) => s.deriv().eval(t).to_vec2(),
    };
    if v.hypot() > 0. { v.normalize() } else { v }
}

fn turned(v: Vec2) -> Vec2 {
    Vec2::new(-v.y, v.x)
}

/// A corner's replacement: where it leaves the side before, where it joins
/// the side after (both as parameters) and what goes between.
struct Cut {
    leave: f64,
    join: f64,
    between: Vec<PathEl>,
}

/// The cut of the corner between `before` and `after`, or `None` when it
/// doesn't fit on them.
fn cut(before: PathSeg, after: PathSeg, size: f64, style: CornerCut) -> Option<Cut> {
    // Both sides seen leaving the corner.
    let back = before.reverse();
    match style {
        CornerCut::Bevel => {
            let along = |side: PathSeg| {
                let length = side.arclen(ACCURACY);
                (size <= length + ACCURACY)
                    .then(|| side.inv_arclen(size.min(length), ACCURACY).min(1.))
            };
            let (leave, join) = (along(back)?, along(after)?);
            Some(Cut {
                leave: 1. - leave,
                join,
                between: vec![PathEl::LineTo(after.eval(join))],
            })
        }
        CornerCut::Round => {
            let side = departure(back)?.cross(departure(after)?).signum();
            let centre = |t: f64| back.eval(t) + turned(direction_at(back, t)) * side * size;
            let gap = |t: f64| after.nearest(centre(t), ACCURACY).distance_sq.sqrt() - size;
            // The circle that touches the side before slides away from the
            // corner until it also touches the side after.
            let mut far = (1..=STEPS)
                .map(|step| step as f64 / STEPS as f64)
                .find(|&t| gap(t) >= -ACCURACY)?;
            let mut near = far - 1. / STEPS as f64;
            for _ in 0..50 {
                let middle = (near + far) / 2.;
                if gap(middle) >= 0. {
                    far = middle;
                } else {
                    near = middle;
                }
            }
            let centre = centre(far);
            let join = after.nearest(centre, ACCURACY).t;
            let (from, to) = (back.eval(far) - centre, after.eval(join) - centre);
            // Past the end of the side after, it only comes near its end.
            if to.dot(direction_at(after, join)).abs() > 1e-3 * size {
                return None;
            }
            let sweep = from.cross(to).atan2(from.dot(to));
            let arc = kurbo::Arc::new(centre, Vec2::new(size, size), from.atan2(), sweep, 0.);
            let mut between: Vec<_> = arc.append_iter(ARC_MM).collect();
            // End exactly on the side.
            if let Some(PathEl::CurveTo(_, _, end)) = between.last_mut() {
                *end = after.eval(join);
            }
            Some(Cut {
                leave: 1. - far,
                join,
                between,
            })
        }
    }
}

/// Cut the corners at `nodes`; nothing changes unless every one fits.
pub(super) fn cut_corners(
    contours: &mut [NodeContour],
    nodes: &[NodeRef],
    size: f64,
    style: CornerCut,
) -> Result<(), DocumentError> {
    let what = match style {
        CornerCut::Round => "radius",
        CornerCut::Bevel => "bevel",
    };
    if !(size.is_finite() && size > 0.) {
        return Err(invalid(format!("The {what} must be more than 0 mm")));
    }
    if nodes.is_empty() {
        return Err(invalid("Select the corners to change"));
    }
    let too_large = || {
        invalid(format!(
            "A {what} of {size:.2} mm doesn't fit there; use a smaller one"
        ))
    };
    let mut done = contours.to_vec();
    for (index, contour) in contours.iter().enumerate() {
        let count = contour.nodes.len();
        let mut cuts: Vec<Option<Cut>> = (0..count).map(|_| None).collect();
        for r in nodes.iter().filter(|r| r.contour == index) {
            contour.node(*r)?;
            if contour.is_end(r.node) {
                return Err(invalid("The end of an open path has no corner"));
            }
            let before = contour.segment((r.node + count - 1) % count);
            let after = contour.segment(r.node);
            let turn = departure(before.reverse())
                .zip(departure(after))
                .map(|(back, on)| (-back).cross(on).atan2((-back).dot(on)).abs());
            match turn {
                Some(turn) if turn < SMOOTH_ANGLE => {
                    return Err(invalid("The path is already smooth there"));
                }
                // The path doubles back on itself: nothing to round between.
                Some(turn) if turn > std::f64::consts::PI - SMOOTH_ANGLE => {
                    return Err(too_large());
                }
                Some(_) => {}
                None => return Err(invalid("The corner has a side with no length")),
            }
            cuts[r.node] = Some(cut(before, after, size, style).ok_or_else(too_large)?);
        }
        if cuts.iter().all(Option::is_none) {
            continue;
        }
        let first = contour.nodes[0].point;
        let start = cuts[0]
            .as_ref()
            .map_or(k(first), |cut| contour.segment(0).eval(cut.join));
        let mut path = BezPath::new();
        path.move_to(start);
        for i in 0..contour.segment_count() {
            let next = (i + 1) % count;
            let from = cuts[i].as_ref().map_or(0., |cut| cut.join);
            let to = cuts[next].as_ref().map_or(1., |cut| cut.leave);
            let side = contour.segment(i);
            // Two cuts on one side must not overlap.
            if from > to + 1e-9 {
                return Err(too_large());
            }
            if to > from && side.subsegment(from..to).arclen(ACCURACY) > ACCURACY {
                path.push(side.subsegment(from..to).as_path_el());
            }
            if let Some(cut) = &cuts[next] {
                path.extend(cut.between.iter().copied());
            }
        }
        if contour.closed {
            path.close_path();
        }
        let mut cut = from_path(&path);
        let mut cut = cut.pop().ok_or_else(too_large)?;
        if cut.closed {
            merge_ends(&mut cut);
        }
        done[index] = cut;
    }
    if let Some(r) = nodes.iter().find(|r| r.contour >= contours.len()) {
        check(contours, *r)?;
    }
    contours.clone_from_slice(&done);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn polygon(points: &[(f64, f64)], closed: bool) -> Vec<NodeContour> {
        vec![NodeContour {
            nodes: points.iter().map(|&(x, y)| Node::corner(p(x, y))).collect(),
            closed,
        }]
    }
    fn at(nodes: &[usize]) -> Vec<NodeRef> {
        nodes
            .iter()
            .map(|&node| NodeRef { contour: 0, node })
            .collect()
    }
    fn area(contours: &[NodeContour]) -> f64 {
        kurbo::Shape::area(&to_path(contours)).abs()
    }
    /// Every bend of the path, in degrees.
    fn sharpest(c: &NodeContour) -> f64 {
        let n = c.nodes.len();
        (0..n)
            .filter(|&i| !c.is_end(i))
            .map(|i| {
                let back = departure(c.segment((i + n - 1) % n).reverse()).unwrap();
                let on = departure(c.segment(i)).unwrap();
                (-back).cross(on).atan2((-back).dot(on)).abs().to_degrees()
            })
            .fold(0., f64::max)
    }
    const SQUARE: [(f64, f64); 4] = [(0., 0.), (20., 0.), (20., 20.), (0., 20.)];

    #[test]
    fn one_or_all_corners_of_a_square_round_and_bevel() {
        let missing = 1. - std::f64::consts::FRAC_PI_4;
        for nodes in [vec![0], vec![2], vec![0, 1, 2, 3]] {
            let mut round = polygon(&SQUARE, true);
            cut_corners(&mut round, &at(&nodes), 5., CornerCut::Round).unwrap();
            let n = nodes.len() as f64;
            assert!((area(&round) - (400. - n * 25. * missing)).abs() < 32. * ARC_MM);
            assert_eq!(round[0].nodes.len(), 4 + nodes.len());
            if nodes.len() == 4 {
                assert!(sharpest(&round[0]) < 0.01);
            }
            let mut bevel = polygon(&SQUARE, true);
            cut_corners(&mut bevel, &at(&nodes), 5., CornerCut::Bevel).unwrap();
            assert!((area(&bevel) - (400. - n * 12.5)).abs() < 1e-6);
            assert!(bevel[0].closed && round[0].closed);
        }
        // Exactly half a side: the sides are used up and it still closes.
        let mut full = polygon(&SQUARE, true);
        cut_corners(&mut full, &at(&[0, 1, 2, 3]), 10., CornerCut::Round).unwrap();
        assert!((area(&full) - 100. * std::f64::consts::PI).abs() < 63. * ARC_MM);
        assert_eq!(full[0].nodes.len(), 4);
    }

    #[test]
    fn sharp_and_wide_corners_get_an_arc_that_touches_both_sides() {
        for degrees in [20_f64, 60., 135., 170.] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let mut path = polygon(&[(200., 0.), (0., 0.), (200. * cos, 200. * sin)], false);
            cut_corners(&mut path, &at(&[1]), 3., CornerCut::Round).unwrap();
            // The arc starts r / tan(half the angle) from the corner.
            let reach = 3. / (degrees.to_radians() / 2.).tan();
            assert!((path[0].nodes[1].point.x - reach).abs() < 1e-5, "{degrees}");
            assert!(sharpest(&path[0]) < 0.1, "{degrees}");
            assert!(!path[0].closed);
        }
    }

    /// A half disc: its flat side meets the curve at right angles.
    #[test]
    fn a_corner_between_a_line_and_a_curve_rounds_smoothly() {
        let mut path = BezPath::new();
        path.move_to((0., 0.));
        path.line_to((40., 0.));
        path.extend(
            kurbo::Arc::new((20., 0.), (20., 20.), 0., std::f64::consts::PI, 0.).append_iter(1e-4),
        );
        path.close_path();
        let mut half = from_path(&path);
        let before = area(&half);
        cut_corners(&mut half, &at(&[0, 1]), 4., CornerCut::Round).unwrap();
        assert!(sharpest(&half[0]) < 0.5, "{}", sharpest(&half[0]));
        let after = area(&half);
        assert!(
            after < before && after > before - 2. * 16.,
            "{before} {after}"
        );
        // The rounding of the right corner is 4 mm from both sides' centres.
        let reach = ((20_f64 - 4.).powi(2) - 16.).sqrt();
        let touch = half[0]
            .nodes
            .iter()
            .any(|n| (n.point.x - (20. + reach)).abs() < 1e-3 && n.point.y.abs() < 1e-6);
        assert!(touch, "{:?}", half[0].nodes);
        let mut bevel = from_path(&path);
        cut_corners(&mut bevel, &at(&[1]), 4., CornerCut::Bevel).unwrap();
        assert!(
            bevel[0]
                .nodes
                .iter()
                .any(|n| (n.point.x - 36.).abs() < 1e-6)
        );
    }

    #[test]
    fn what_does_not_fit_is_refused_and_changes_nothing() {
        let refused = |points: &[(f64, f64)], closed, nodes: &[usize], size, style| {
            let mut path = polygon(points, closed);
            let before = path.clone();
            let error = cut_corners(&mut path, &at(nodes), size, style).unwrap_err();
            assert_eq!(path, before);
            error.to_string()
        };
        use CornerCut::{Bevel, Round};
        for (nodes, size, style) in [
            (&[1][..], 20.5, Round),
            (&[1], 20.5, Bevel),
            // Each fits alone, but not both on their shared side.
            (&[0, 1], 10.5, Round),
            (&[0, 1], 10.5, Bevel),
        ] {
            let error = refused(&SQUARE, true, nodes, size, style);
            assert!(error.contains("doesn't fit there"), "{error}");
        }
        for size in [0., -1., f64::NAN] {
            assert!(refused(&SQUARE, true, &[0], size, Round).contains("more than 0 mm"));
        }
        assert!(refused(&SQUARE, true, &[], 1., Round).contains("Select the corners"));
        assert!(refused(&SQUARE, false, &[0], 1., Round).contains("no corner"));
        assert!(refused(&SQUARE, true, &[9], 1., Round).contains("does not exist"));
        let straight = [(0., 0.), (10., 0.), (20., 0.)];
        assert!(refused(&straight, false, &[1], 1., Round).contains("already smooth"));
        let back = [(0., 0.), (10., 0.), (0., 0.)];
        assert!(refused(&back, false, &[1], 1., Round).contains("doesn't fit"));
    }
}
