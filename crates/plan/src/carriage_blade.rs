//! Paths of the two blades in the multi-function carriage. The machine turns
//! them with its W axis, in degrees, so the job says where the blade points:
//! it turns along the outline, and at a sharp corner it is lifted, turned in
//! the air and put down again.
//!
//! W accumulates through a block: a turn in the air always goes on to the next
//! positive angle, and each block ends on a whole turn.
use crate::blade::{clean, distance, heading, inner_first, is_closed, mat_height_mm};
use crate::foil::{HotPenCalibration, accessory_job, outside_bed, round2, round3, studio_xyz, um};
use crate::job::{MotionLineMetadata, PlanarJobContext, PlanarJobError, PreparedPlanarJob};
use crate::model::{Document, Point, Shape};
use crate::score::{PlanarTranslation, plain_decimal};
use crate::tool::Tool;

/// The carriage sits 29 mm left of the head's own coordinates.
const CARRIAGE_TO_HEAD_X_MM: f64 = -29.;
/// Where the blade touches the material when the machine has no calibration.
const DEFAULT_REFERENCE_Z_MM: f64 = 24.4;
/// What the machine's own calibration can give: X and Y up to 3 mm, the height
/// from 21.2 to 27 mm and W up to 5 degrees, each with some room.
const MAX_SHIFT_MM: f64 = 5.;
const REFERENCE_Z_RANGE_MM: std::ops::RangeInclusive<f64> = 20.0..=28.0;
const MAX_ZERO_ANGLE_DEG: f64 = 10.;
/// Turns above this are made in the air.
const LIFT_ABOVE_DEG: f64 = 10.;
/// The cutting blade stays down through the short steps of a curve, turning in
/// place, unless the turn is a real corner.
const CURVE_STEP_MM: f64 = 0.6;
const CURVE_CORNER_DEG: f64 = 60.;
/// Largest turn in one move while the blade is down.
const TURN_STEP_DEG: f64 = 10.;
/// The rotary blade can't follow a tight curve, so its steps are this long:
/// below about 2 mm of radius each one is then a corner to lift at.
const ROTARY_STEP_MM: f64 = 0.3;
/// How far those steps may leave the outline.
const ROTARY_OFF_MM: f64 = 0.03;
/// Along steps shorter than this the blade turns while it moves.
const TURN_IN_PLACE_FROM_MM: f64 = 2.;
/// Each pass of the cutting blade but the last stops this much higher.
const PASS_STEP_MM: f64 = 0.1;
/// Most path points in one job.
const MAX_POINTS: usize = 400_000;

/// A blade the carriage turns.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CarriageBlade {
    Cutting,
    Rotary,
}
impl CarriageBlade {
    pub fn of(tool: Tool) -> Option<Self> {
        match tool {
            Tool::CuttingBlade => Some(Self::Cutting),
            Tool::RotaryBlade => Some(Self::Rotary),
            _ => None,
        }
    }
    pub fn tool(self) -> Tool {
        match self {
            Self::Cutting => Tool::CuttingBlade,
            Self::Rotary => Tool::RotaryBlade,
        }
    }
    /// How far a closed outline is cut past its start.
    pub fn overcut_mm(self) -> f64 {
        match self {
            Self::Cutting => 1.,
            Self::Rotary => 2.,
        }
    }
    /// How far the carriage's axis runs ahead of the cut, where `heavier` says
    /// whether at least that many grams press. A heavily pressed round blade
    /// cuts ahead of its axis instead.
    fn lead_mm(self, heavier: impl Fn(u16) -> bool) -> f64 {
        match self {
            Self::Cutting => 3.1,
            Self::Rotary if heavier(1700) => -1.1,
            Self::Rotary if heavier(1300) => -1.,
            Self::Rotary if heavier(1000) => -0.8,
            Self::Rotary => 0.,
        }
    }
    /// The bed edge the blade can't reach.
    fn margin_mm(self) -> f64 {
        match self {
            Self::Cutting => 2.5,
            Self::Rotary => 0.,
        }
    }
}

/// The carriage's calibration as the machine keeps it, in micrometres and
/// thousandths of a degree. Zero means not calibrated.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct CarriageCalibration {
    pub x_um: i32,
    pub y_um: i32,
    pub z_um: i32,
    /// What W reads when the blade points along X.
    pub w_mdeg: i32,
}
impl CarriageCalibration {
    /// From the three reply values: position, height and angle.
    pub fn from_values(xy: Option<&str>, z: Option<&str>, w: Option<&str>) -> Self {
        let read = |value: Option<&str>| studio_xyz(value.unwrap_or(""));
        let [x, y, _] = read(xy);
        let [_, _, height] = read(z);
        let [angle, _, _] = read(w);
        Self {
            x_um: um(x),
            y_um: um(y),
            z_um: um(height),
            w_mdeg: um(angle),
        }
    }
    /// Machine X/Y = design X/Y − offset.
    pub fn offset_mm(self) -> (f64, f64) {
        (
            round3(-CARRIAGE_TO_HEAD_X_MM + f64::from(self.x_um) / 1000.),
            round3(f64::from(self.y_um) / 1000.),
        )
    }
    fn reference_z_mm(self) -> f64 {
        if self.z_um == 0 {
            DEFAULT_REFERENCE_Z_MM
        } else {
            f64::from(self.z_um) / 1000.
        }
    }
    fn zero_angle_deg(self) -> f64 {
        f64::from(self.w_mdeg) / 1000.
    }
    /// A value outside what the machine's calibration can give would press or
    /// place the blade wrongly.
    fn plausible(self) -> bool {
        let shift = |value: i32| f64::from(value).abs() / 1000. <= MAX_SHIFT_MM;
        shift(self.x_um)
            && shift(self.y_um)
            && REFERENCE_Z_RANGE_MM.contains(&self.reference_z_mm())
            && self.zero_angle_deg().abs() <= MAX_ZERO_ANGLE_DEG
    }
}

/// What a job for one of these blades was made with.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct CarriageBladeSetup {
    pub blade: CarriageBlade,
    pub calibration: CarriageCalibration,
}
impl CarriageBladeSetup {
    /// How far the axis is ahead of the cut with the blade at height `v`.
    pub fn lead_at(self, v: f64) -> f64 {
        let pressed = round2(v - self.calibration.reference_z_mm());
        self.blade.lead_mm(|grams| pressed >= pressure_mm(grams))
    }
}

/// How far down, in millimetres, the carriage presses with this many grams.
fn pressure_mm(pressure_g: u16) -> f64 {
    let g = f64::from(pressure_g);
    let mm = match pressure_g {
        0..90 => 0.0124 * g - 0.548,
        90..167 => 0.0257 * g - 1.6769,
        167..271 => 0.0116 * g + 0.6751,
        271..744 => 0.0055 * g + 2.3613,
        _ => 0.0022 * g + 4.8473,
    };
    round2(mm).max(0.)
}

fn along(point: Point, angle_deg: f64, by: f64) -> Point {
    let angle = angle_deg.to_radians();
    Point {
        x: point.x + by * angle.cos(),
        y: point.y + by * angle.sin(),
    }
}

/// The signed turn between two headings, at most half a turn.
fn turn(from: f64, to: f64) -> f64 {
    180. - (180. - (to - from)).rem_euclid(360.)
}

/// `outline` followed `laps` times, and on past the start when it is closed.
fn with_overcut(outline: &[Point], laps: u8, overcut_mm: f64) -> Vec<Point> {
    let mut points = outline.to_vec();
    if !is_closed(outline) {
        return points;
    }
    for _ in 1..laps {
        points.extend_from_slice(&outline[1..]);
    }
    let mut left = overcut_mm;
    for pair in outline.windows(2) {
        let length = distance(pair[0], pair[1]);
        if length >= left {
            points.push(along(pair[0], heading(pair[0], pair[1]).to_degrees(), left));
            break;
        }
        points.push(pair[1]);
        left -= length;
    }
    points
}

/// The outline in steps of at least [`ROTARY_STEP_MM`] where it stays in place.
fn longer_steps(outline: &[Point]) -> Vec<Point> {
    let mut kept = vec![outline[0]];
    let mut from = 0;
    for at in 1..outline.len() - 1 {
        let (start, next) = (outline[from], outline[at + 1]);
        let near = |p: &Point| {
            crate::engraving_geometry::segment_distance(*p, start, next) <= ROTARY_OFF_MM
        };
        if distance(start, outline[at]) >= ROTARY_STEP_MM
            || !outline[from + 1..=at].iter().all(near)
        {
            kept.push(outline[at]);
            from = at;
        }
    }
    kept.push(outline[outline.len() - 1]);
    kept
}

/// One stroke, from putting the blade down to the last lift.
struct Stroke {
    contour: usize,
    pass: u8,
    points: Vec<Point>,
    cut_v: f64,
}

/// The strokes of one outline. The cutting blade goes round once per pass,
/// each a little deeper; the rotary blade goes round without a stop. An open
/// line is cut there and back.
fn strokes(
    blade: CarriageBlade,
    contour: usize,
    outline: &[Point],
    passes: u8,
    cut_v: f64,
) -> Vec<Stroke> {
    let closed = is_closed(outline);
    let longer;
    let outline = if blade == CarriageBlade::Rotary {
        longer = longer_steps(outline);
        &longer
    } else {
        outline
    };
    if closed && blade == CarriageBlade::Rotary {
        return vec![Stroke {
            contour,
            pass: 0,
            points: with_overcut(outline, passes, blade.overcut_mm()),
            cut_v,
        }];
    }
    (0..passes)
        .map(|pass| {
            let mut points = with_overcut(outline, 1, blade.overcut_mm());
            if !closed && pass % 2 == 1 {
                points.reverse();
            }
            let above = match blade {
                CarriageBlade::Cutting => f64::from(passes - 1 - pass) * PASS_STEP_MM,
                CarriageBlade::Rotary => 0.,
            };
            Stroke {
                contour,
                pass,
                points,
                cut_v: round2(cut_v - above),
            }
        })
        .collect()
}

/// The lines cut on one shape, for the preview: small outlines first, each
/// with the part cut past its start.
pub(crate) fn shape_paths(blade: CarriageBlade, shape: &Shape) -> Option<Vec<Vec<Point>>> {
    Some(
        outlines(shape)?
            .iter()
            .map(|outline| with_overcut(outline, 1, blade.overcut_mm()))
            .collect(),
    )
}

fn outlines(shape: &Shape) -> Option<Vec<Vec<Point>>> {
    let geometry = crate::engraving_geometry::shape_geometry(shape).ok()?;
    let mut outlines: Vec<Vec<Point>> = crate::engraving_geometry::region_contours(&geometry.path)
        .ok()?
        .iter()
        .filter_map(|contour| clean(contour))
        .collect();
    inner_first(&mut outlines);
    (!outlines.is_empty()).then_some(outlines)
}

/// Writes one block of moves and keeps where the blade points.
struct Writer<'a> {
    text: String,
    lines: usize,
    metadata: Vec<MotionLineMetadata>,
    length_mm: f64,
    /// Heading in degrees, accumulated since the start of the block.
    w: f64,
    zero_deg: f64,
    offset: (f64, f64),
    lead: f64,
    up_v: f64,
    stroke: Option<(u64, &'a Stroke)>,
}
impl Writer<'_> {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.lines += text.matches('\n').count();
    }
    /// The axis position that puts the cut at `point` with the present heading.
    fn xy(&self, point: Point) -> String {
        let axis = along(point, self.w, self.lead);
        format!(
            "X{:.3} Y{:.3} ",
            tidy(axis.x - self.offset.0),
            tidy(axis.y - self.offset.1)
        )
    }
    fn angle(&self) -> String {
        format!("W{:.3}", tidy(self.w + self.zero_deg))
    }
    /// A move with the blade in the material.
    fn cut(&mut self, words: &str) -> Result<(), PlanarJobError> {
        self.push(&format!("G1 {words}\n"));
        if !words.starts_with('X') {
            return Ok(());
        }
        if self.metadata.len() == MAX_POINTS {
            return Err(PlanarJobError::OutputTooLarge);
        }
        let (object_id, stroke) = self.stroke.expect("cutting moves belong to a stroke");
        self.metadata.push(MotionLineMetadata {
            line_number: u32::try_from(self.lines).map_err(|_| PlanarJobError::OutputTooLarge)?,
            object_id,
            contour_index: u32::try_from(stroke.contour).ok(),
            pass_index: stroke.pass,
            row_index: None,
            raster_phase: None,
        });
        Ok(())
    }
    /// Turn in the air to `heading_deg` over `at`, then go down.
    fn put_down(&mut self, at: Point, heading_deg: f64, cut_v: f64) {
        let by = (heading_deg - self.w).rem_euclid(360.);
        // A rounding error backwards is not a whole turn.
        self.w += if by > 360. - 1e-6 { 0. } else { by };
        let text = format!("G0 {}\nG0 {}\nG0 V{cut_v:.3}\n", self.xy(at), self.angle());
        self.push(&text);
    }
    fn lift(&mut self) {
        self.push(&format!("G0 V{:.3}\n", self.up_v));
    }
    /// Turn around the cut at `at` with the blade down.
    fn turn_down(&mut self, at: Point, by_deg: f64) -> Result<(), PlanarJobError> {
        let steps = (by_deg.abs() / TURN_STEP_DEG).ceil().max(1.) as usize;
        for _ in 0..steps {
            self.w += by_deg / steps as f64;
            let words = if self.lead == 0. {
                self.angle()
            } else {
                format!("{}{}", self.xy(at), self.angle())
            };
            self.cut(&words)?;
        }
        Ok(())
    }
    fn stroke(&mut self, blade: CarriageBlade) -> Result<(), PlanarJobError> {
        let (_, stroke) = self.stroke.expect("a stroke to write");
        let points = &stroke.points;
        let first = heading(points[0], points[1]).to_degrees();
        self.put_down(points[0], first, stroke.cut_v);
        let words = self.angle();
        self.cut(&words)?;
        for (index, pair) in points.windows(2).enumerate() {
            let length = distance(pair[0], pair[1]);
            let to = heading(pair[0], pair[1]).to_degrees();
            let by = if index == 0 { 0. } else { turn(self.w, to) };
            let curve = blade == CarriageBlade::Cutting
                && length <= CURVE_STEP_MM
                && by.abs() <= CURVE_CORNER_DEG;
            self.length_mm += length;
            if by.abs() > LIFT_ABOVE_DEG + 1e-6 && !curve {
                self.lift();
                self.put_down(pair[0], to, stroke.cut_v);
            } else if by.abs() > LIFT_ABOVE_DEG
                || (by.abs() > 1e-6 && length >= TURN_IN_PLACE_FROM_MM)
            {
                self.turn_down(pair[0], by)?;
            } else if by.abs() > 1e-6 {
                self.w += by;
                let words = format!("{}{}", self.xy(pair[1]), self.angle());
                self.cut(&words)?;
                continue;
            }
            let words = self.xy(pair[1]);
            self.cut(&words)?;
        }
        self.lift();
        Ok(())
    }
}

/// Without the minus sign of a rounded zero.
fn tidy(value: f64) -> f64 {
    let value = round3(value);
    if value == 0. { 0. } else { value }
}

/// A job for a blade in the carriage, which makes all of the output.
pub(crate) fn prepare_carriage_blade_job(
    document: &Document,
    context: &PlanarJobContext,
    blade: CarriageBlade,
) -> Result<PreparedPlanarJob, PlanarJobError> {
    let tool = blade.tool();
    let accessories = context.profile.resolved_accessories()?;
    let calibration = accessories
        .carriage_blade
        .map(|setup| setup.calibration)
        .unwrap_or_default();
    if !calibration.plausible() {
        return Err(PlanarJobError::CarriageCalibration);
    }
    let mut context = *context;
    context.profile = context
        .profile
        .with_carriage_blade(CarriageBladeSetup { blade, calibration })?;
    let on_mat = document.output_on_mat();
    let mat = if on_mat {
        mat_height_mm(accessories.hot_pen.unwrap_or(HotPenCalibration::default()))
    } else {
        0.
    };
    let mut shapes: Vec<&Shape> = document
        .output_shapes(crate::output::OutputScope::PRIMARY)
        .collect();
    let rank = document.output_rank();
    shapes.sort_by_key(|shape| rank(shape.id()));
    let bed = {
        let sheet = crate::bed_clip::BedRect::for_document(
            document,
            PlanarTranslation::document_coordinates(),
        );
        let (low, high) = (
            blade.margin_mm(),
            crate::job::MACHINE_BED_MM - blade.margin_mm(),
        );
        crate::bed_clip::BedRect {
            min_x: sheet.min_x.max(low),
            min_y: sheet.min_y.max(low),
            max_x: sheet.max_x.min(high),
            max_y: sheet.max_y.min(high),
        }
    };
    let mut out = Writer {
        text: String::new(),
        lines: 0,
        metadata: Vec::new(),
        length_mm: 0.,
        w: 0.,
        zero_deg: calibration.zero_angle_deg(),
        offset: calibration.offset_mm(),
        lead: 0.,
        up_v: if on_mat { 4. } else { 20. },
        stroke: None,
    };
    out.push(crate::job::GENERAL_HEAD);
    out.push("\n");
    let mut all = Vec::with_capacity(shapes.len());
    for shape in shapes {
        let object_id = shape.id();
        let settings = document
            .processing_settings
            .iter()
            .find(|binding| binding.shape_id == object_id)
            .ok_or(PlanarJobError::ImageNeedsLaser { object_id })?
            .blade_of(tool)
            .settings;
        settings
            .validate(tool)
            .map_err(|_| PlanarJobError::Blade { object_id })?;
        let outlines = outlines(shape).ok_or(PlanarJobError::Blade { object_id })?;
        // The part cut past the start lies on the outline too.
        for &point in outlines.iter().flatten() {
            if !bed.contains(point) {
                return Err(outside_bed(&bed, point, object_id));
            }
        }
        let pressed = pressure_mm(settings.pressure_g);
        let cut_v = round2(pressed + calibration.reference_z_mm() - mat);
        let strokes: Vec<Stroke> = outlines
            .iter()
            .enumerate()
            .flat_map(|(index, outline)| strokes(blade, index, outline, settings.passes, cut_v))
            .collect();
        all.push((
            object_id,
            settings.speed_mm_s,
            blade.lead_mm(|grams| settings.pressure_g >= grams),
            strokes,
        ));
    }
    for (object_id, speed_mm_s, lead, strokes) in &all {
        out.w = 0.;
        out.lead = *lead;
        out.push(&format!(
            "#algorithm:1170819\n# M1 LITE ACTIVE KNIFE VECTOR START\nM4010 S5\nM204 V0\n\nG1 S0 F{}\n",
            plain_decimal(speed_mm_s * 60.)
        ));
        for stroke in strokes {
            out.stroke = Some((*object_id, stroke));
            out.stroke(blade)?;
        }
        // On to a whole turn, which M4000 takes as the new zero.
        let end = ((out.w + 1e-6) / 360.).floor() * 360. + 360.;
        out.push(&format!(
            "G0 W{end:.3}\nM4000\nG0 W0.000\n\n# motion_end\n# M1 LITE ACTIVE KNIFE VECTOR TAIL\n\n"
        ));
        if out.text.len() > crate::job_archive::MAX_LASER_TASK_BYTES {
            return Err(PlanarJobError::OutputTooLarge);
        }
    }
    out.push(crate::job::GENERAL_TAIL);
    Ok(accessory_job(
        document,
        &context,
        out.text,
        out.metadata,
        out.length_mm,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::{MaterialCategory, PlanarAccessories, PlanarSetupProfile};

    const SQUARE: &str =
        r#"{"kind":"rectangle","id":1,"x":100.0,"y":100.0,"width":20.0,"height":20.0}"#;

    fn path(points: &[(f64, f64)]) -> String {
        let points: Vec<_> = points
            .iter()
            .map(|(x, y)| format!(r#"{{"x":{x:?},"y":{y:?}}}"#))
            .collect();
        format!(
            r#"{{"kind":"path","id":1,"points":[{}]}}"#,
            points.join(",")
        )
    }

    /// A circle around (110, 110).
    fn ellipse(radius: f64) -> String {
        format!(
            r#"{{"kind":"ellipse","id":1,"radius_x":{radius:?},"radius_y":{radius:?},"transform":{{"scale_x":1.0,"scale_y":1.0,"translate_x":110.0,"translate_y":110.0}}}}"#
        )
    }

    fn sheet(tool: Tool, shape: &str) -> Document {
        let mut document = Document {
            tool,
            ..Document::default()
        };
        document.shapes.push(serde_json::from_str(shape).unwrap());
        let mut binding = crate::material_context::VectorAssignment::defaults(1);
        binding.blade_mut(tool).settings.pressure_g = 45;
        document.processing_settings.push(binding);
        document
    }

    fn prepare(
        document: &Document,
        calibration: Option<CarriageCalibration>,
    ) -> Result<PreparedPlanarJob, PlanarJobError> {
        let mut accessories = PlanarAccessories::neutral();
        accessories.carriage_blade = calibration.map(|calibration| CarriageBladeSetup {
            blade: CarriageBlade::of(document.tool).unwrap(),
            calibration,
        });
        crate::job::prepare_ordinary_planar_job(
            document,
            PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories),
                material_category: MaterialCategory::Wood,
                translation: PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.),
            },
        )
    }

    /// The moves of the first block, without the spaces at their ends.
    fn moves(document: &Document) -> Vec<String> {
        let job = prepare(document, None).unwrap();
        for entry in &job.motion_line_metadata {
            let line = job.gcode.lines().nth(entry.line_number as usize - 1);
            assert!(line.unwrap().starts_with("G1 X"), "{line:?}");
        }
        job.gcode
            .lines()
            .skip_while(|line| !line.starts_with("G1 S0"))
            .take_while(|line| *line != "M4000")
            .map(|line| line.trim_end().to_owned())
            .collect()
    }

    fn lifts(moves: &[String]) -> usize {
        moves.iter().filter(|line| *line == "G0 V20.000").count()
    }

    #[test]
    fn a_square_is_cut_side_by_side_and_past_its_start() {
        // The cutting blade's axis runs 3.1 mm ahead, the rotary blade's on
        // the cut; they go 1 and 2 mm past the start.
        assert_eq!(
            moves(&sheet(Tool::CuttingBlade, SQUARE)),
            [
                "G1 S0 F600",
                "G0 X74.100 Y100.000",
                "G0 W0.000",
                "G0 V24.410",
                "G1 W0.000",
                "G1 X94.100 Y100.000",
                "G0 V20.000",
                "G0 X91.000 Y103.100",
                "G0 W90.000",
                "G0 V24.410",
                "G1 X91.000 Y123.100",
                "G0 V20.000",
                "G0 X87.900 Y120.000",
                "G0 W180.000",
                "G0 V24.410",
                "G1 X67.900 Y120.000",
                "G0 V20.000",
                "G0 X71.000 Y116.900",
                "G0 W270.000",
                "G0 V24.410",
                "G1 X71.000 Y96.900",
                "G0 V20.000",
                "G0 X74.100 Y100.000",
                "G0 W360.000",
                "G0 V24.410",
                "G1 X75.100 Y100.000",
                "G0 V20.000",
                "G0 W720.000",
            ]
        );
        let rotary = moves(&sheet(Tool::RotaryBlade, SQUARE));
        assert_eq!(rotary[1], "G0 X71.000 Y100.000");
        assert_eq!(
            rotary[rotary.len() - 3..],
            ["G1 X73.000 Y100.000", "G0 V20.000", "G0 W720.000"]
        );
    }

    #[test]
    fn a_turn_to_the_right_goes_on_to_the_next_positive_angle() {
        let line = path(&[(100., 100.), (110., 100.), (120., 94.)]);
        let moves = moves(&sheet(Tool::RotaryBlade, &line));
        assert!(moves.contains(&"G0 W329.036".into()), "{moves:?}");
        assert_eq!(moves.last().unwrap(), "G0 W360.000");
    }

    #[test]
    fn gentle_turns_and_curves_stay_down_and_corners_lift() {
        let bend = |y: f64| path(&[(100., 100.), (110., 100.), (120., 100. + y)]);
        for tool in [Tool::CuttingBlade, Tool::RotaryBlade] {
            assert_eq!(lifts(&moves(&sheet(tool, &bend(1.7)))), 1, "{tool:?}");
            assert_eq!(lifts(&moves(&sheet(tool, &bend(1.8)))), 2, "{tool:?}");
            assert_eq!(lifts(&moves(&sheet(tool, &ellipse(10.)))), 1, "{tool:?}");
        }
        // The cut itself stays on the corner while the blade turns there.
        let gentle = moves(&sheet(Tool::CuttingBlade, &bend(0.8748866)));
        assert!(gentle.contains(&"G1 X84.088 Y100.270 W5.000".into()));
        let gentle = moves(&sheet(Tool::RotaryBlade, &bend(0.8748866)));
        assert!(gentle.contains(&"G1 W5.000".into()));
        // The cutting blade also follows a small circle without a lift.
        assert_eq!(lifts(&moves(&sheet(Tool::CuttingBlade, &ellipse(0.5)))), 1);
        let tight = lifts(&moves(&sheet(Tool::RotaryBlade, &ellipse(1.))));
        assert!(tight > 8, "{tight}");
    }

    /// Every cutting point, back from the axis to the cut, lies on the circle.
    #[test]
    fn the_cut_stays_on_a_circle() {
        let job = prepare(&sheet(Tool::CuttingBlade, &ellipse(3.)), None).unwrap();
        let word = |line: &str, letter: char| {
            line.split_whitespace()
                .find_map(|word| word.strip_prefix(letter)?.parse::<f64>().ok())
        };
        let mut w = 0.;
        let mut seen = 0;
        for line in job.gcode.lines() {
            w = word(line, 'W').unwrap_or(w);
            if let (true, Some(x), Some(y)) =
                (line.starts_with("G1 X"), word(line, 'X'), word(line, 'Y'))
            {
                let cut = along(Point { x: x + 29., y }, w, -3.1);
                let radius = (cut.x - 110.).hypot(cut.y - 110.);
                assert!((radius - 3.).abs() < 0.02, "{line}: {radius}");
                seen += 1;
            }
        }
        assert!(seen > 20);
    }

    /// The longer steps of the rotary blade keep to the circle, and only a tight
    /// one needs lifts.
    #[test]
    fn the_rotary_blade_stays_on_a_circle_and_lifts_only_on_a_tight_one() {
        for (radius, most_lifts) in [(10., 1), (3., 1), (2., 10), (1., 30)] {
            let moves = moves(&sheet(Tool::RotaryBlade, &ellipse(radius)));
            assert!(lifts(&moves) <= most_lifts, "{radius}: {}", lifts(&moves));
            let points: Vec<Point> = moves
                .iter()
                .filter_map(|line| {
                    let mut words = line.strip_prefix("G1 X")?.split(" Y");
                    let x: f64 = words.next()?.parse().ok()?;
                    let y = words.next()?.split(' ').next()?.parse().ok()?;
                    Some(Point { x: x + 29., y })
                })
                .collect();
            for pair in points.windows(2) {
                let middle = Point {
                    x: f64::midpoint(pair[0].x, pair[1].x),
                    y: f64::midpoint(pair[0].y, pair[1].y),
                };
                for point in [pair[0], middle] {
                    let off = ((point.x - 110.).hypot(point.y - 110.) - radius).abs();
                    assert!(off < 0.04, "{radius}: {off}");
                }
            }
        }
    }

    #[test]
    fn passes_go_deeper_or_round_and_an_open_line_is_cut_there_and_back() {
        let passes = |tool, shape: &str| {
            let mut document = sheet(tool, shape);
            document.processing_settings[0]
                .blade_mut(tool)
                .settings
                .passes = 3;
            moves(&document)
        };
        let heights = |moves: &[String]| {
            let mut heights: Vec<String> = moves
                .iter()
                .filter(|line| line.starts_with("G0 V24"))
                .cloned()
                .collect();
            heights.dedup();
            heights
        };
        let deeper = ["G0 V24.210", "G0 V24.310", "G0 V24.410"];
        let line = path(&[(100., 100.), (120., 100.)]);
        let cut = passes(Tool::CuttingBlade, &line);
        assert_eq!(heights(&cut), deeper);
        assert!(cut.contains(&"G0 W180.000".into()));
        assert_eq!(heights(&passes(Tool::CuttingBlade, SQUARE)), deeper);
        let round = passes(Tool::RotaryBlade, &ellipse(10.));
        assert_eq!((heights(&round).len(), lifts(&round)), (1, 1));
        assert_eq!(lifts(&passes(Tool::RotaryBlade, &line)), 3);
    }

    #[test]
    fn holes_come_first_and_the_preview_shows_the_overcut() {
        let shape: Shape = serde_json::from_str(SQUARE).unwrap();
        let paths = shape_paths(CarriageBlade::Rotary, &shape).unwrap();
        assert_eq!(paths[0].len(), 6);
        assert_eq!(paths[0][5], Point { x: 102., y: 100. });
        let square = |from: f64, side: f64| {
            [(0., 0.), (1., 0.), (1., 1.), (0., 1.), (0., 0.)]
                .map(|(x, y)| Point {
                    x: from + x * side,
                    y: from + y * side,
                })
                .to_vec()
        };
        let mut outlines = vec![square(0., 20.), square(5., 3.)];
        inner_first(&mut outlines);
        assert_eq!(outlines[0][0].x, 5.);
    }

    #[test]
    fn the_cutting_blade_keeps_off_the_bed_edge() {
        let at = |x: f64| {
            format!(
                r#"{{"kind":"rectangle","id":1,"x":{x:?},"y":100.0,"width":20.0,"height":20.0}}"#
            )
        };
        let cut = |tool, x| prepare(&sheet(tool, &at(x)), None).map(|_| ());
        assert_eq!(cut(Tool::CuttingBlade, 2.5), Ok(()));
        assert_eq!(cut(Tool::CuttingBlade, 277.5), Ok(()));
        for x in [2., 278.] {
            assert_eq!(
                cut(Tool::CuttingBlade, x),
                Err(PlanarJobError::OutsideBed {
                    object_id: 1,
                    overrun_um: 500,
                    scan: false
                })
            );
            assert_eq!(cut(Tool::RotaryBlade, x), Ok(()));
        }
        assert!(cut(Tool::RotaryBlade, 281.).is_err());
    }

    #[test]
    fn the_calibration_moves_raises_and_turns_the_blade() {
        let calibration = CarriageCalibration::from_values(
            Some("X0.5Y-0.2Z0"),
            Some("X0Y0Z23.8"),
            Some("X2Y0Z0"),
        );
        let document = sheet(Tool::RotaryBlade, SQUARE);
        let gcode = prepare(&document, Some(calibration)).unwrap().gcode;
        assert!(
            gcode.contains("G0 X70.500 Y100.200 \nG0 W2.000\nG0 V23.810\nG1 W2.000\n"),
            "{gcode}"
        );
        assert!(
            gcode.contains("G0 W92.000\n") && gcode.contains("G0 W720.000\nM4000\nG0 W0.000\n")
        );
        for (xy, z, w) in [
            ("X9Y0Z0", "", ""),
            ("", "Z31", ""),
            ("", "Z3", ""),
            ("", "", "X90"),
        ] {
            let wrong = CarriageCalibration::from_values(Some(xy), Some(z), Some(w));
            assert_eq!(
                prepare(&document, Some(wrong)).err(),
                Some(PlanarJobError::CarriageCalibration)
            );
        }
    }

    #[test]
    fn the_mat_raises_the_cutting_blade_and_never_the_rotary_one() {
        let mut document = sheet(Tool::CuttingBlade, SQUARE);
        document.electrostatic_mat = true;
        let on_mat = moves(&document);
        assert!(on_mat.contains(&"G0 V11.910".into()) && on_mat.contains(&"G0 V4.000".into()));
        // It is refused on the mat, so its heights never allow for one.
        document.tool = Tool::RotaryBlade;
        let rotary = moves(&document);
        document.electrostatic_mat = false;
        assert_eq!(rotary, moves(&document));
        assert!(rotary.contains(&"G0 V20.000".into()));
    }

    #[test]
    fn heavy_pressure_moves_the_rotary_blade_back() {
        assert_eq!(
            [45, 100, 200, 300, 500, 1000, 2800].map(pressure_mm),
            [0.01, 0.89, 3., 4.01, 5.11, 7.05, 11.01]
        );
        let starts = |pressure_g| {
            let mut document = sheet(Tool::RotaryBlade, SQUARE);
            document.processing_settings[0]
                .rotary_blade
                .settings
                .pressure_g = pressure_g;
            moves(&document)[1].clone()
        };
        assert_eq!(starts(999), "G0 X71.000 Y100.000");
        assert_eq!(starts(1000), "G0 X70.200 Y100.000");
        assert_eq!(starts(1300), "G0 X70.000 Y100.000");
        assert_eq!(starts(1700), "G0 X69.900 Y100.000");
        let mut document = sheet(Tool::CuttingBlade, SQUARE);
        document.processing_settings[0]
            .cutting_blade
            .settings
            .pressure_g = 501;
        assert!(prepare(&document, None).is_err());
    }

    #[test]
    fn the_archive_names_the_blade() {
        use crate::job_archive::{TaskTool, build_single_task_archive, build_task_archive};
        for (tool, name) in [
            (Tool::CuttingBlade, "1-active_cut_gcode.txt"),
            (Tool::RotaryBlade, "1-active_disc_gcode.txt"),
        ] {
            let job = prepare(&sheet(tool, SQUARE), None).unwrap();
            let blade = job.context.profile.carriage_blade().unwrap().blade;
            let archive = build_task_archive(job.gcode.as_bytes(), Some(blade)).unwrap();
            assert_eq!(archive.description.t_0.tool_type, "Knife_Driving");
            assert_eq!(archive.description.t_0.file_name, name);
            assert_eq!(archive.tools, [TaskTool::from(blade)]);
            // Never taken for a laser task.
            assert!(build_single_task_archive(job.gcode.as_bytes()).is_err());
        }
    }
}
