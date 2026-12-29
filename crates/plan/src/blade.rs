//! Path of the fine-point blade, a drag blade on the accessory side. Its tip
//! trails the holder's axis, so the axis runs ahead of the outline and swivels
//! around each corner; otherwise corners come out rounded.
//!
//! Before an object the blade is turned to its first heading by a short drag
//! off the artwork, and before each lift to the next outline's heading.
use crate::foil::{HotPenCalibration, accessory_job, check_on_bed, pressure_mm};
use crate::job::{MotionLineMetadata, PlanarJobContext, PlanarJobError, PreparedPlanarJob};
use crate::model::{Document, Point, Shape};
use crate::score::{PlanarTranslation, plain_decimal};
use crate::tool::Tool;

/// How far the tip trails the holder's axis.
pub const TIP_OFFSET_MM: f64 = 0.5;
/// How far a closed outline is cut past its start, so the piece comes free.
pub const OVERCUT_MM: f64 = 1.;
/// Largest turn made in one step while swivelling.
const SWIVEL_STEP_RADIANS: f64 = std::f64::consts::PI / 18.;
/// Turns smaller than this need no swivel: the tip follows by itself.
const FREE_TURN_RADIANS: f64 = std::f64::consts::PI / 60.;
/// Points closer than this are one point.
const SAME_POINT_MM: f64 = 1e-6;
/// Where the blade is turned to its first heading, left of the artwork, and
/// over which distance.
const ALIGN_FROM: Point = Point { x: -6., y: 4. };
const ALIGN_MM: f64 = 4.;
/// Most path points in one job.
const MAX_BLADE_POINTS: usize = 400_000;

/// Height of the electrostatic mat when the machine has no calibration for it,
/// and the lowest calibrated height that makes sense.
const DEFAULT_MAT_HEIGHT_MM: f64 = 12.5;
const LOWEST_MAT_HEIGHT_MM: f64 = 9.;

/// V heights of the blade: raised, touching the material, and cutting.
struct Heights {
    up: f64,
    touch: f64,
    cut: f64,
}
impl Heights {
    fn new(calibration: HotPenCalibration, pressure_g: u16, on_mat: bool) -> Self {
        let mat = if on_mat {
            mat_height_mm(calibration)
        } else {
            0.
        };
        let touch = calibration.reference_z_mm() - mat;
        Self {
            up: if on_mat { 4. } else { 20. },
            touch,
            cut: ((pressure_mm(pressure_g) + touch) * 100.).round() / 100.,
        }
    }
}

/// How much the electrostatic mat raises the material.
pub(crate) fn mat_height_mm(calibration: HotPenCalibration) -> f64 {
    Some(f64::from(calibration.mat_height_um) / 1000.)
        .filter(|height| *height >= LOWEST_MAT_HEIGHT_MM)
        .unwrap_or(DEFAULT_MAT_HEIGHT_MM)
}

pub(crate) fn distance(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

fn ahead(point: Point, angle: f64) -> Point {
    Point {
        x: point.x + TIP_OFFSET_MM * angle.cos(),
        y: point.y + TIP_OFFSET_MM * angle.sin(),
    }
}

/// Without repeated points, and `None` when nothing is left to cut.
pub(crate) fn clean(outline: &[Point]) -> Option<Vec<Point>> {
    let mut points: Vec<Point> = Vec::with_capacity(outline.len());
    for &point in outline {
        if points
            .last()
            .is_none_or(|&last| distance(last, point) > SAME_POINT_MM)
        {
            points.push(point);
        }
    }
    (points.len() >= 2).then_some(points)
}

pub(crate) fn is_closed(points: &[Point]) -> bool {
    points.len() > 3 && distance(points[0], points[points.len() - 1]) <= SAME_POINT_MM
}

pub(crate) fn heading(from: Point, to: Point) -> f64 {
    (to.y - from.y).atan2(to.x - from.x)
}

/// Swivel the blade around `at`, from one heading to another.
fn swivel(path: &mut Vec<Point>, at: Point, from: f64, to: f64) {
    use std::f64::consts::{PI, TAU};
    let turn = (to - from + PI).rem_euclid(TAU) - PI;
    if turn.abs() < FREE_TURN_RADIANS {
        return;
    }
    let steps = (turn.abs() / SWIVEL_STEP_RADIANS).ceil() as usize;
    for step in 1..=steps {
        path.push(ahead(at, from + turn * step as f64 / steps as f64));
    }
}

/// The holder's path that makes the tip follow `points`, `passes` times when
/// they are closed, then turns to the heading `next`.
fn holder_path(points: &[Point], passes: u8, next: Option<f64>) -> Vec<Point> {
    let mut points = points.to_vec();
    if is_closed(&points) {
        let once = points.clone();
        for _ in 1..passes {
            points.extend_from_slice(&once[1..]);
        }
        // Cut on over the start, around its corners when they are close.
        let mut left = OVERCUT_MM;
        for pair in once.windows(2) {
            let length = distance(pair[0], pair[1]);
            if length >= left {
                let t = left / length;
                points.push(Point {
                    x: pair[0].x + (pair[1].x - pair[0].x) * t,
                    y: pair[0].y + (pair[1].y - pair[0].y) * t,
                });
                break;
            }
            points.push(pair[1]);
            left -= length;
        }
    }
    let mut path: Vec<Point> = Vec::with_capacity(points.len() * 2);
    let mut before = heading(points[0], points[1]);
    path.push(ahead(points[0], before));
    for pair in points.windows(2) {
        let angle = heading(pair[0], pair[1]);
        swivel(&mut path, pair[0], before, angle);
        path.push(ahead(pair[1], angle));
        before = angle;
    }
    if let Some(next) = next {
        swivel(&mut path, points[points.len() - 1], before, next);
    }
    path
}

/// Twice the area inside a closed outline; none for an open one.
fn area(points: &[Point]) -> f64 {
    if !is_closed(points) {
        return 0.;
    }
    points
        .windows(2)
        .map(|p| p[0].x * p[1].y - p[1].x * p[0].y)
        .sum::<f64>()
        .abs()
}

pub(crate) fn inner_first(outlines: &mut [Vec<Point>]) {
    outlines.sort_by(|a, b| area(a).total_cmp(&area(b)));
}

/// The outlines to cut for one shape: small ones first, so holes are cut while
/// the piece is still held.
pub(crate) fn shape_outlines(shape: &Shape) -> Option<Vec<Vec<Point>>> {
    let geometry = crate::engraving_geometry::shape_geometry(shape).ok()?;
    let mut outlines: Vec<Vec<Point>> = crate::engraving_geometry::region_contours(&geometry.path)
        .ok()?
        .iter()
        .filter_map(|contour| clean(contour))
        .collect();
    inner_first(&mut outlines);
    (!outlines.is_empty()).then_some(outlines)
}

/// G-code with its line count, for the line numbers of the cutting moves.
struct Program {
    text: String,
    lines: usize,
}
impl Program {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.lines += text.matches('\n').count();
    }
}

/// A job for a sheet cut with the fine-point blade; `None` for another tool or
/// without output.
pub(crate) fn prepare_blade_job(
    document: &Document,
    context: &PlanarJobContext,
) -> Result<Option<PreparedPlanarJob>, PlanarJobError> {
    if document.tool != Tool::FineBlade || !crate::foil::uses_accessory(document) {
        return Ok(None);
    }
    let calibration = context
        .profile
        .resolved_accessories()?
        .hot_pen
        .unwrap_or_default();
    let offset = calibration.offset_mm();
    let mut shapes: Vec<&Shape> = document
        .output_shapes(crate::output::OutputScope::PRIMARY)
        .collect();
    let rank = document.output_rank();
    shapes.sort_by_key(|shape| rank(shape.id()));
    let bed =
        crate::bed_clip::BedRect::for_document(document, PlanarTranslation::document_coordinates());
    let xy = |p: Point| format!("X{:.3} Y{:.3} \n", p.x - offset.0, p.y - offset.1);
    let mut program = Program {
        text: String::new(),
        lines: 0,
    };
    program.push(crate::job::GENERAL_HEAD);
    program.push("\n");
    let mut metadata = Vec::new();
    let mut length = 0.;
    for shape in shapes {
        let object_id = shape.id();
        let settings = document
            .processing_settings
            .iter()
            .find(|binding| binding.shape_id == object_id)
            .ok_or(PlanarJobError::ImageNeedsLaser { object_id })?
            .blade
            .settings;
        settings
            .validate(Tool::FineBlade)
            .map_err(|_| PlanarJobError::Blade { object_id })?;
        let outlines = shape_outlines(shape).ok_or(PlanarJobError::Blade { object_id })?;
        for &point in outlines.iter().flatten() {
            check_on_bed(&bed, point, point, offset, object_id)?;
        }
        // An open outline is cut again from its start; a closed one goes round.
        let strokes: Vec<(usize, u8, &Vec<Point>)> = outlines
            .iter()
            .enumerate()
            .flat_map(|(index, outline)| {
                let repeats = if is_closed(outline) {
                    1
                } else {
                    settings.passes
                };
                (0..repeats).map(move |pass| (index, pass, outline))
            })
            .collect();
        let first = |stroke: &(usize, u8, &Vec<Point>)| heading(stroke.2[0], stroke.2[1]);
        let v = Heights::new(calibration, settings.pressure_g, document.electrostatic_mat);
        let turned = first(&strokes[0]);
        let align_to = Point {
            x: ALIGN_FROM.x + ALIGN_MM * turned.cos(),
            y: ALIGN_FROM.y + ALIGN_MM * turned.sin(),
        };
        program.push(&format!(
            "#algorithm:1170819\n# M1 LITE KNIFE VECTOR START\nM4010 S4\nM204 V1\n\nG1 S0 F{}\nG0 {}G0 V{:.3}\nG0 {}G0 V{:.3}\n",
            plain_decimal(settings.speed_mm_s * 60.),
            xy(ALIGN_FROM),
            v.touch,
            xy(align_to),
            v.up,
        ));
        for (index, stroke) in strokes.iter().enumerate() {
            let &(contour, pass_index, outline) = stroke;
            let path = holder_path(outline, settings.passes, strokes.get(index + 1).map(first));
            if metadata.len() + path.len() > MAX_BLADE_POINTS {
                return Err(PlanarJobError::OutputTooLarge);
            }
            for &point in &path {
                // The holder runs ahead of the outline and may pass the edge.
                check_on_bed(&bed, outline[0], point, offset, object_id)?;
            }
            program.push(&format!("G0 {}G0 V{:.3}\n", xy(path[0]), v.cut));
            for pair in path.windows(2) {
                length += distance(pair[0], pair[1]);
                program.push(&format!("G1 {}", xy(pair[1])));
                metadata.push(MotionLineMetadata {
                    line_number: u32::try_from(program.lines)
                        .map_err(|_| PlanarJobError::OutputTooLarge)?,
                    object_id,
                    contour_index: u32::try_from(contour).ok(),
                    pass_index,
                    row_index: None,
                    raster_phase: None,
                });
            }
            program.push(&format!("G0 V{:.3}\n", v.up));
        }
        program.push("\n# motion_end\n# M1 LITE KNIFE VECTOR TAIL\n\n");
    }
    program.push(crate::job::GENERAL_TAIL);
    Ok(Some(accessory_job(
        document,
        context,
        program.text,
        metadata,
        length,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(list: &[(f64, f64)]) -> Vec<Point> {
        list.iter().map(|&(x, y)| Point { x, y }).collect()
    }

    fn path_of(outline: &[Point], passes: u8, next: Option<f64>) -> Vec<Point> {
        clean(outline).map_or(Vec::new(), |points| holder_path(&points, passes, next))
    }

    /// Drags a tip behind the holder, as the material does, and returns its
    /// track. The tip starts pointing `start` radians away from the holder.
    fn drag(path: &[Point], start: f64) -> Vec<Point> {
        let mut tip = Point {
            x: path[0].x + TIP_OFFSET_MM * start.cos(),
            y: path[0].y + TIP_OFFSET_MM * start.sin(),
        };
        let mut track = vec![tip];
        for pair in path.windows(2) {
            let length = (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y);
            let steps = (length / 0.005).ceil().max(1.) as usize;
            for step in 1..=steps {
                let t = step as f64 / steps as f64;
                let (x, y) = (
                    pair[0].x + (pair[1].x - pair[0].x) * t,
                    pair[0].y + (pair[1].y - pair[0].y) * t,
                );
                let gap = (tip.x - x).hypot(tip.y - y);
                tip = Point {
                    x: x + (tip.x - x) * TIP_OFFSET_MM / gap,
                    y: y + (tip.y - y) * TIP_OFFSET_MM / gap,
                };
                track.push(tip);
            }
        }
        track
    }

    fn to_outline(p: Point, outline: &[Point]) -> f64 {
        outline
            .windows(2)
            .map(|s| {
                let (dx, dy) = (s[1].x - s[0].x, s[1].y - s[0].y);
                let t = ((p.x - s[0].x) * dx + (p.y - s[0].y) * dy) / (dx * dx + dy * dy);
                let t = t.clamp(0., 1.);
                (p.x - s[0].x - t * dx).hypot(p.y - s[0].y - t * dy)
            })
            .fold(f64::INFINITY, f64::min)
    }

    fn shapes() -> Vec<Vec<Point>> {
        let square = points(&[(0., 0.), (20., 0.), (20., 20.), (0., 20.), (0., 0.)]);
        let clockwise = square.iter().rev().copied().collect();
        // A 20 degree tip, and a notch that turns the other way.
        let sharp = points(&[(0., 0.), (30., 5.), (0., 10.), (12., 5.), (0., 0.)]);
        let circle = (0..=180)
            .map(|i| f64::from(i % 180).to_radians() * 2.)
            .map(|a| Point {
                x: 10. * a.cos(),
                y: 10. * a.sin(),
            })
            .collect();
        vec![square, clockwise, sharp, circle]
    }

    #[test]
    fn a_dragged_tip_follows_the_outline_and_reaches_every_corner() {
        for outline in shapes() {
            let first = (outline[1].y - outline[0].y).atan2(outline[1].x - outline[0].x);
            let track = drag(&path_of(&outline, 1, None), first + std::f64::consts::PI);
            for &tip in &track {
                assert!(to_outline(tip, &outline) < 0.03, "{tip:?} left the outline");
            }
            for corner in &outline {
                let nearest = track
                    .iter()
                    .map(|t| (t.x - corner.x).hypot(t.y - corner.y))
                    .fold(f64::INFINITY, f64::min);
                assert!(nearest < 0.03, "missed {corner:?} by {nearest}");
            }
            // Without the correction the same blade cuts the corners.
            let plain = drag(&outline, first + std::f64::consts::PI);
            if outline.len() < 10 {
                assert!(plain.iter().any(|&t| to_outline(t, &outline) > 0.1));
            }
        }
    }

    #[test]
    fn a_closed_outline_is_cut_past_its_start_and_an_open_one_is_not() {
        let square = &shapes()[0];
        let end = *path_of(square, 1, None).last().unwrap();
        assert!((end.x - OVERCUT_MM - TIP_OFFSET_MM).abs() < 1e-9 && end.y.abs() < 1e-9);
        // An outline shorter than the overcut goes round once more, no further.
        let tiny = points(&[(0., 0.), (0.1, 0.), (0.1, 0.1), (0., 0.)]);
        assert!(path_of(&tiny, 1, None).len() < 200);
        let line = points(&[(0., 0.), (10., 0.)]);
        let path = path_of(&line, 1, None);
        assert_eq!(path, points(&[(0.5, 0.), (10.5, 0.)]));
        assert!(path_of(&points(&[(1., 1.), (1., 1.)]), 1, None).is_empty());
        assert!(path_of(&[], 1, None).is_empty());
    }

    /// A 20 mm square at (100, 100) and its G-code moves.
    fn square_job(edit: impl Fn(&mut Document)) -> Vec<String> {
        let shape: Shape = serde_json::from_str(
            r#"{"kind":"rectangle","id":1,"x":100.0,"y":100.0,"width":20.0,"height":20.0}"#,
        )
        .unwrap();
        let mut document = Document {
            tool: Tool::FineBlade,
            ..Document::default()
        };
        document.shapes.push(shape);
        document
            .processing_settings
            .push(crate::material_context::VectorAssignment::defaults(1));
        edit(&mut document);
        let mut accessories = crate::job::PlanarAccessories::neutral();
        accessories.hot_pen = Some(HotPenCalibration::from_values(
            Some("X-0.3Y-0.2Z0"),
            Some("X0Y0Z23.8"),
        ));
        let context = PlanarJobContext {
            profile: crate::job::PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories),
            material_category: crate::job::MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(26.),
        };
        let job = prepare_blade_job(&document, &context).unwrap().unwrap();
        for entry in &job.motion_line_metadata {
            let line = job.gcode.lines().nth(entry.line_number as usize - 1);
            assert!(line.unwrap().starts_with("G1 X"), "{line:?}");
        }
        let start = job.gcode.find("# M1 LITE KNIFE VECTOR START").unwrap();
        job.gcode[start..]
            .lines()
            .take_while(|line| *line != "# motion_end")
            .map(|line| line.trim_end().to_owned())
            .collect()
    }

    #[test]
    fn a_square_makes_the_expected_moves() {
        let moves = square_job(|_| {});
        assert_eq!(
            moves[..12],
            [
                "# M1 LITE KNIFE VECTOR START",
                "M4010 S4",
                "M204 V1",
                "",
                "G1 S0 F1200",
                "G0 X14.300 Y4.200",
                "G0 V23.800",
                "G0 X18.300 Y4.200",
                "G0 V20.000",
                "G0 X120.800 Y100.200",
                "G0 V25.140",
                "G1 X140.800 Y100.200",
            ]
        );
        // Around each corner, then 1 mm past the start.
        for corner in [
            "G1 X140.300 Y100.700",
            "G1 X140.300 Y120.700",
            "G1 X139.800 Y120.200",
            "G1 X119.800 Y120.200",
            "G1 X120.300 Y119.700",
            "G1 X120.300 Y99.700",
            "G1 X120.800 Y100.200",
        ] {
            assert!(moves.iter().any(|line| line == corner), "{corner}");
        }
        assert_eq!(
            moves[moves.len() - 3..],
            ["G1 X121.800 Y100.200", "G0 V20.000", ""]
        );
    }

    #[test]
    fn the_mat_raises_every_height() {
        let moves = square_job(|document| document.electrostatic_mat = true);
        let heights: Vec<&String> = moves.iter().filter(|l| l.starts_with("G0 V")).collect();
        assert_eq!(
            heights,
            ["G0 V11.300", "G0 V4.000", "G0 V12.640", "G0 V4.000"]
        );
        // A calibrated mat height is used, an impossible one is not.
        let v =
            |mat| Heights::new(HotPenCalibration::default().with_mat(Some(mat)), 100, true).touch;
        assert_eq!((v("Z12"), v("Z3"), v("")), (13., 12.5, 12.5));
    }

    #[test]
    fn passes_go_round_a_closed_outline_and_retrace_an_open_one() {
        let lifts = |moves: &[String]| moves.iter().filter(|l| *l == "G0 V25.140").count();
        let three = |document: &mut Document| {
            document.processing_settings[0].blade.settings.passes = 3;
        };
        let once = square_job(|_| {}).len();
        let closed = square_job(three);
        assert_eq!(lifts(&closed), 1);
        assert!(closed.len() > 2 * once);
        let open = square_job(|document| {
            three(document);
            document.shapes[0] = serde_json::from_str(
                r#"{"kind":"path","id":1,"points":[{"x":100.0,"y":100.0},{"x":120.0,"y":100.0},{"x":120.0,"y":120.0}]}"#,
            )
            .unwrap();
        });
        assert_eq!(lifts(&open), 3);
        // Turned back to the first heading before the lift.
        let lift = open.iter().position(|l| l == "G1 X140.800 Y120.200");
        assert!(
            lift.is_some_and(|i| open[i + 1] == "G0 V20.000"),
            "{open:?}"
        );
    }

    #[test]
    fn holes_are_cut_before_the_outline() {
        let square = points(&[(0., 0.), (20., 0.), (20., 20.), (0., 20.), (0., 0.)]);
        let hole = points(&[(5., 5.), (8., 5.), (8., 8.), (5., 8.), (5., 5.)]);
        let mut outlines = vec![square.clone(), hole.clone()];
        inner_first(&mut outlines);
        assert_eq!(outlines, [hole, square]);
    }
}
