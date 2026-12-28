//! Leads: a short cut in the waste before and after a closed cut, so that the
//! mark where the laser starts and stops is not on the part. A lead is a
//! straight line that meets the outline at an angle. It stays on the waste side
//! (outside an outline, inside a hole), clear of its own object and on the bed;
//! one that reaches another object is reported, not moved.
use crate::cut_path::{CutPath, CutStep, Stretch, closed, is_hole, twice_area};
use crate::engraving_geometry::contains_point;
use crate::hand_tabs::nearest_on;
use crate::job::MACHINE_BED_MM;
use crate::model::{Point, ProcessingMode};
use crate::score::quantize;
use crate::shared_edges::Outline;
use lasercraft_model::layer_operations::source_id;
use std::f64::consts::{PI, TAU};

/// A lead keeps this far from its own object, or half the room if there is
/// less.
const CLEARANCE_MM: f64 = 0.5;
/// Shorter leads are left out.
const MIN_MM: f64 = 0.1;
/// Lines this near the end of a lead on its outline are the outline itself.
const TOUCH_MM: f64 = 0.01;
const PROBE_MM: f64 = 0.05;

/// The directions in which a cut reaches and leaves a point of its outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Joint {
    pub arrives: (f64, f64),
    pub leaves: (f64, f64),
}

/// Where leads can join a cut, and the outline it follows.
#[derive(Clone, Debug)]
pub(crate) struct LeadPlaces {
    pub outline: Vec<Point>,
    pub lead_in: Option<Joint>,
    pub lead_out: Option<Joint>,
}

/// The joint `s` mm along a closed outline whose edges have these `lengths`.
pub(crate) fn joint(outline: &[Point], lengths: &[f64], s: f64) -> Option<Joint> {
    let perimeter: f64 = lengths.iter().sum();
    let s = s.rem_euclid(perimeter);
    let direction = |i: usize| {
        let (a, b) = (outline[i], outline[i + 1]);
        ((b.x - a.x) / lengths[i], (b.y - a.y) / lengths[i])
    };
    let edges: Vec<usize> = (0..lengths.len()).filter(|&i| lengths[i] > 0.0).collect();
    let mut at = 0.0;
    for (n, &i) in edges.iter().enumerate() {
        if s < at + lengths[i] - 1e-9 {
            let before = edges[(n + edges.len() - 1) % edges.len()];
            return Some(Joint {
                arrives: direction(if s > at + 1e-9 { i } else { before }),
                leaves: direction(i),
            });
        }
        at += lengths[i];
    }
    // Rounding put `s` at the end, which is also the start.
    Some(Joint {
        arrives: direction(*edges.last()?),
        leaves: direction(*edges.first()?),
    })
}

/// An outline another cut can run into, with its box.
pub(crate) struct Area<'a> {
    object_id: u64,
    cuts: bool,
    points: &'a [Point],
    bounds: (Point, Point),
}

impl<'a> Area<'a> {
    pub fn new(object_id: u64, cuts: bool, points: &'a [Point]) -> Self {
        Self {
            object_id,
            cuts,
            points,
            bounds: bounds(points),
        }
    }

    fn holds(&self, p: Point) -> bool {
        let (low, high) = self.bounds;
        (low.x..=high.x).contains(&p.x)
            && (low.y..=high.y).contains(&p.y)
            && closed(self.points)
            && contains_point(self.points, p)
    }

    /// All of `inner` lies within this outline, seen at up to 16 of its points,
    /// and it is not the same line.
    fn encloses(&self, inner: &[Point]) -> bool {
        let step = inner.len().div_ceil(16).max(1);
        inner.iter().step_by(step).all(|&p| self.holds(p))
            && nearest_on(self.points, inner[0]).is_some_and(|(.., d)| d > PROBE_MM)
    }
}

pub(crate) fn bounds(points: &[Point]) -> (Point, Point) {
    let mut low = Point {
        x: f64::INFINITY,
        y: f64::INFINITY,
    };
    let mut high = Point {
        x: f64::NEG_INFINITY,
        y: f64::NEG_INFINITY,
    };
    for p in points {
        low = Point {
            x: low.x.min(p.x),
            y: low.y.min(p.y),
        };
        high = Point {
            x: high.x.max(p.x),
            y: high.y.max(p.y),
        };
    }
    (low, high)
}

/// How far along the ray from `from` in direction `u` the edge `a`-`b` is.
fn hit(from: Point, u: (f64, f64), a: Point, b: Point) -> Option<f64> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let across = u.0 * dy - u.1 * dx;
    if across.abs() < 1e-12 {
        return None;
    }
    let (px, py) = (a.x - from.x, a.y - from.y);
    let along_ray = (px * dy - py * dx) / across;
    let along_edge = (px * u.1 - py * u.0) / across;
    (along_ray >= 0.0 && (-1e-9..=1.0 + 1e-9).contains(&along_edge)).then_some(along_ray)
}

fn offset(p: Point, u: (f64, f64), distance: f64) -> Point {
    Point {
        x: p.x + u.0 * distance,
        y: p.y + u.1 * distance,
    }
}

/// What became of the leads of one outline.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LeadReport {
    /// Leads that reach another object, from the outline outwards.
    pub crossing: Vec<[Point; 2]>,
    /// Leads made shorter, or left out, for lack of room.
    pub shortened: usize,
}

/// Add the leads of `outline` to its `path`. `own` are the other outlines of
/// its object, `others` the outlines of the other objects.
pub(crate) fn add_leads(outline: &Outline, path: &mut CutPath, areas: &[Area]) -> LeadReport {
    let mut report = LeadReport::default();
    let Some(places) = path.leads.take() else {
        return report;
    };
    let item = outline.item;
    // Outlines another operation of this object follows are not in the way.
    let id = item.source.id();
    let other = |a: &Area| source_id(a.object_id) != source_id(id);
    let ring = &places.outline;
    let options = &item.settings.cut_options;
    // Each object around this one that cuts makes its inside a hole, and the
    // hole in that one a part again.
    let within = areas
        .iter()
        .filter(|a| a.cuts && other(a) && a.encloses(outline.points))
        .count();
    let hole = is_hole(item, outline.contour, outline.points[0]) ^ (within % 2 == 1);
    let side = twice_area(ring).signum() * if hole { 1.0 } else { -1.0 };
    // The other outlines of this object. Its own one, before a kerf offset, is
    // told by its first point.
    let own: Vec<&Area> = areas
        .iter()
        .filter(|a| a.object_id == id && !std::ptr::eq(a.points, outline.points))
        .collect();
    let (left, top) = (-item.translation.x_offset_mm, -item.translation.y_offset_mm);
    let corners = [
        (left, top),
        (left + MACHINE_BED_MM, top),
        (left + MACHINE_BED_MM, top + MACHINE_BED_MM),
        (left, top + MACHINE_BED_MM),
        (left, top),
    ]
    .map(|(x, y)| Point { x, y });
    // The room from `from` in direction `u`, to the object or the bed's edge.
    let room = |from: Point, u: (f64, f64), wanted: f64| {
        let nearest = |points: &[Point], least: f64| {
            points
                .windows(2)
                .filter_map(|e| hit(from, u, e[0], e[1]))
                .filter(|&t| t > least)
                .fold(f64::INFINITY, f64::min)
        };
        let reach = wanted + CLEARANCE_MM;
        let object = own
            .iter()
            .filter(|a| {
                let (low, high) = a.bounds;
                (low.x - reach..=high.x + reach).contains(&from.x)
                    && (low.y - reach..=high.y + reach).contains(&from.y)
            })
            .map(|a| nearest(a.points, 0.0))
            .fold(nearest(ring, TOUCH_MM), f64::min);
        let clear = (object - CLEARANCE_MM).max(object / 2.0);
        // On the edge of the bed there is no room beyond it.
        let bed = nearest(&corners, -1.0);
        wanted.min(clear).min(bed)
    };
    let mut lead = |at: Point, joint: Joint, wanted: f64, angle: f64, leads_in: bool| {
        let (leaves, back) = (joint.leaves, (-joint.arrives.0, -joint.arrives.1));
        let waste = (-leaves.1 * side, leaves.0 * side);
        // The waste spans `span` round the point, from the edge that leaves it
        // to the one that arrives.
        let mut span =
            (back.0 * waste.0 + back.1 * waste.1).atan2(back.0 * leaves.0 + back.1 * leaves.1);
        if span <= 1e-9 {
            span += TAU;
        }
        // In a corner narrower than a straight edge, the angle shrinks with it.
        let straight = span.min(PI);
        let ray = |turn: f64| {
            let turn = if leads_in { turn } else { span - turn };
            let (sin, cos) = turn.sin_cos();
            (
                leaves.0 * cos + waste.0 * sin,
                leaves.1 * cos + waste.1 * sin,
            )
        };
        let asked = ray((PI - angle.to_radians()) * straight / PI);
        let steep = ray(straight / 2.0);
        let (mut u, mut length) = (asked, room(at, asked, wanted));
        // Where the room is short, straight away from the outline may have more.
        if length < wanted {
            let other = room(at, steep, wanted);
            if other > length {
                (u, length) = (steep, other);
            }
        }
        if length < wanted - 1e-9 {
            report.shortened += 1;
        }
        let tip = offset(at, u, length);
        let tip = Point {
            x: quantize(tip.x).ok()?,
            y: quantize(tip.y).ok()?,
        };
        if length < MIN_MM || contains_point(ring, tip) != hole {
            return None;
        }
        let (near, inside) = (offset(at, u, PROBE_MM), offset(at, u, -PROBE_MM));
        let crosses = areas.iter().filter(|a| other(a)).any(|a| {
            let (low, high) = a.bounds;
            if low.x > at.x.max(tip.x)
                || high.x < at.x.min(tip.x)
                || low.y > at.y.max(tip.y)
                || high.y < at.y.min(tip.y)
            {
                return false;
            }
            let reach = length - PROBE_MM;
            let meets = a
                .points
                .windows(2)
                .filter_map(|e| hit(near, u, e[0], e[1]))
                .any(|t| t <= reach);
            meets || (a.holds(tip) && !a.holds(inside))
        });
        if crosses {
            report.crossing.push([at, tip]);
        }
        Some(tip)
    };
    let start = path.start;
    if let Some(joint) = places.lead_in
        && let Some(tip) = lead(
            start,
            joint,
            options.lead_in_mm,
            options.lead_in_angle_degrees,
            true,
        )
    {
        path.start = tip;
        path.steps.insert(
            0,
            CutStep {
                point: start,
                stretch: Stretch::Cut,
            },
        );
    }
    if let Some(joint) = places.lead_out
        && let Some(end) = path.steps.last().map(|step| step.point)
        && let Some(tip) = lead(
            end,
            joint,
            options.lead_out_mm,
            options.lead_out_angle_degrees,
            false,
        )
    {
        path.steps.push(CutStep {
            point: tip,
            stretch: Stretch::Cut,
        });
    }
    report
}

/// The outlines leads look out for: those of `outlines`, and the boxes of what
/// is engraved.
pub(crate) fn areas<'a>(
    outlines: &'a [Outline<'a>],
    engraved: &'a [(u64, Vec<Point>)],
) -> Vec<Area<'a>> {
    let cut = outlines.iter().filter(|o| o.points.len() > 1).map(|o| {
        let cuts = o.item.mode == ProcessingMode::Cut;
        Area::new(o.item.source.id(), cuts, o.points)
    });
    let engraved = engraved
        .iter()
        .map(|(id, points)| Area::new(*id, false, points));
    cut.chain(engraved).collect()
}

/// The box around `points`, as an outline.
pub(crate) fn boxed(points: impl Iterator<Item = Point>) -> Option<Vec<Point>> {
    let points: Vec<Point> = points.collect();
    let (low, high) = bounds(&points);
    let corner = |x, y| Point { x, y };
    (!points.is_empty()).then(|| vec![low, corner(high.x, low.y), high, corner(low.x, high.y), low])
}

#[cfg(test)]
mod tests {
    use crate::job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, PreparedPlanarJob,
        prepare_ordinary_planar_job, prepare_planar_job,
    };
    use crate::material_context::{VectorAssignment, VectorOperation};
    use crate::model::{CutOptions, Document, Point, Shape};
    use crate::score::PlanarTranslation;

    const LEADS: CutOptions = CutOptions {
        leads_enabled: true,
        ..CutOptions::OFF
    };

    fn square(x: f64, y: f64, side: f64) -> Shape {
        Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 0,
            x,
            y,
            width: side,
            height: side,
        }
    }

    /// Cut squares, each with the start point given for it.
    fn document(shapes: Vec<(Shape, Option<(f64, f64)>)>, options: CutOptions) -> Document {
        let mut document = Document::default();
        for ((mut shape, start), id) in shapes.into_iter().zip(1..) {
            shape.set_id(id);
            let mut assignment = VectorAssignment::defaults(id);
            assignment.active_operation = VectorOperation::Cut;
            assignment.cut.settings.cut_options = options;
            assignment.start_points = at(&shape, start);
            document.shapes.push(shape);
            document.processing_settings.push(assignment);
        }
        document
    }

    fn at(shape: &Shape, start: Option<(f64, f64)>) -> Vec<crate::hand_tabs::TabAnchor> {
        let points: Vec<_> = start.iter().map(|&(x, y)| Point { x, y }).collect();
        crate::hand_tabs::place_starts(shape, &points).unwrap()
    }

    fn context() -> PlanarJobContext {
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: None,
        }
    }

    fn job(document: &Document) -> PreparedPlanarJob {
        prepare_planar_job(document, context()).unwrap()
    }

    /// The motion of each object, without the G and F words.
    fn motion(job: &PreparedPlanarJob) -> Vec<Vec<String>> {
        job.gcode
            .split("\"useOffset\":true}\n")
            .skip(1)
            .map(|block| {
                let block = block.split("# motion_end").next().unwrap();
                let lines = block.lines().filter(|l| !l.is_empty());
                lines.map(|l| l.replace("F960", "")).collect()
            })
            .collect()
    }

    fn one(start: Option<(f64, f64)>, options: CutOptions) -> Vec<String> {
        motion(&job(&document(
            vec![(square(10., 10., 10.), start)],
            options,
        )))
        .remove(0)
    }

    #[test]
    fn the_cut_starts_where_it_is_asked_to() {
        let own = one(None, CutOptions::OFF);
        let corner = [
            "G0X10Y10",
            "G1X20Y10S10",
            "G1X20Y20",
            "G1X10Y20",
            "G1X10Y10",
        ];
        assert_eq!(own, corner);
        assert_eq!(
            one(Some((14., 20.)), CutOptions::OFF),
            [
                "G0X14Y20",
                "G1X10Y20S10",
                "G1X10Y10",
                "G1X20Y10",
                "G1X20Y20",
                "G1X14Y20",
            ]
        );
        // Beside a corner, the corner itself.
        assert_eq!(
            one(Some((19.7, 20.)), CutOptions::OFF),
            [
                "G0X20Y20",
                "G1X10Y20S10",
                "G1X10Y10",
                "G1X20Y10",
                "G1X20Y20",
            ]
        );
    }

    #[test]
    fn leads_run_in_and_out_on_the_waste_side() {
        // Outside, forwards into the cut and on from it: 2 mm at 45 degrees.
        assert_eq!(
            one(Some((15., 10.)), LEADS),
            [
                "G0X13.586Y8.586",
                "G1X15Y10S10",
                "G1X20Y10",
                "G1X20Y20",
                "G1X10Y20",
                "G1X10Y10",
                "G1X15Y10",
                "G1X16.414Y8.586",
            ]
        );
        // Length and angle of each, and none at all.
        let options = CutOptions {
            lead_in_mm: 3.,
            lead_in_angle_degrees: 90.,
            lead_out_mm: 0.,
            ..LEADS
        };
        let cut = one(Some((15., 10.)), options);
        assert_eq!(cut[..2], ["G0X15Y7", "G1X15Y10S10"]);
        assert_eq!(cut.last().unwrap(), "G1X15Y10");
        // From a corner, the lead carries on the line it joins.
        let cut = one(None, LEADS);
        assert_eq!(cut[..2], ["G0X8.586Y8.586", "G1X10Y10S10"]);
        // Every pass has them.
        let mut twice = document(vec![(square(10., 10., 10.), Some((15., 10.)))], LEADS);
        twice.processing_settings[0].cut.settings.passes = 2;
        let twice = motion(&job(&twice)).remove(0);
        assert_eq!(twice.len(), 16);
        assert_eq!(twice[8], "G0X13.586Y8.586");
        assert_eq!(
            twice[8..],
            twice[..8]
                .iter()
                .map(|l| l.replace("S10", ""))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_hole_has_its_leads_inside_even_as_an_object_of_its_own() {
        let nested = vec![
            (square(50., 50., 40.), Some((70., 50.))),
            (square(60., 60., 20.), Some((65., 60.))),
            // A part inside the hole is cut from outside again.
            (square(67., 67., 6.), Some((70., 67.))),
        ];
        let mut source = document(nested, LEADS);
        let cut = job(&source);
        let motion = motion(&cut);
        assert_eq!(motion[0][0], "G0X68.586Y48.586");
        assert_eq!(motion[1][0], "G0X63.586Y61.414");
        assert_eq!(motion[1].last().unwrap(), "G1X66.414Y61.414");
        assert_eq!(motion[2][0], "G0X68.586Y65.586");
        assert!(cut.lead_crossings.is_empty());
        // In a hole's corner both keep between its sides.
        for assignment in &mut source.processing_settings {
            assignment.start_points.clear();
        }
        let corner = &super::tests::motion(&job(&source))[1];
        assert_eq!(corner[0], "G0X60.765Y61.848");
        assert_eq!(corner.last().unwrap(), "G1X61.848Y60.765");
    }

    #[test]
    fn a_lead_shrinks_to_the_room_there_is() {
        let hole = |side: f64, start| {
            document(
                vec![
                    (square(50., 50., 40.), None),
                    (square(60., 60., side), start),
                ],
                LEADS,
            )
        };
        // 45 degrees would run into the side of a 2 mm hole; straight in, it
        // stops 0.5 mm before the far one.
        let source = hole(2., Some((61., 60.)));
        let cut = &motion(&job(&source))[1];
        assert_eq!(cut[0], "G0X61Y61.5");
        assert_eq!(cut.last().unwrap(), "G1X61Y61.5");
        let compiled = crate::processing::compile_processing_document(
            &source,
            PlanarTranslation::document_coordinates(),
        )
        .unwrap();
        let preview = crate::shared_edges::cut_preview(&compiled).unwrap();
        assert_eq!([0, 1].map(|i| preview[i].shortened_leads), [0, 2]);
        // Near the edge of the bed it turns to where it fits; in the corner of
        // the bed there is nowhere left.
        let near = |x: f64, y: f64| {
            let source = document(vec![(square(x, y, 10.), None)], LEADS);
            motion(&job(&source)).remove(0)
        };
        assert_eq!(near(1., 10.)[0], "G0X1Y8");
        assert_eq!(near(1., 1.)[0], "G0X0Y0");
        let corner = near(0., 0.);
        assert_eq!(corner[0], "G0X0Y0");
        assert_eq!(corner.len(), 5);
    }

    #[test]
    fn leads_agree_with_the_other_cut_options() {
        let start = Some((15., 10.));
        // They join the line really cut, after the kerf offset.
        let kerf = CutOptions {
            kerf_enabled: true,
            kerf_distance_mm: 0.1,
            ..LEADS
        };
        let cut = one(start, kerf);
        assert_eq!(cut[..2], ["G0X13.586Y8.486", "G1X15Y9.9S10"]);
        assert_eq!(cut.last().unwrap(), "G1X16.414Y8.486");
        // At a corner the offset line starts at its own corner.
        assert_eq!(one(None, kerf)[1], "G1X9.9Y9.9S10");
        // The lead-out leaves from the end of the overcut.
        let overcut = CutOptions {
            overcut_enabled: true,
            overcut_mm: 1.,
            ..LEADS
        };
        let cut = one(start, overcut);
        assert_eq!(cut[cut.len() - 2..], ["G1X16Y10", "G1X17.414Y8.586"]);
        // Perforation has none: its cut stays on the line.
        let perforation = CutOptions {
            perforation_enabled: true,
            ..LEADS
        };
        assert_eq!(
            one(start, perforation),
            one(
                start,
                CutOptions {
                    leads_enabled: false,
                    ..perforation
                }
            )
        );
        // A tab elsewhere changes nothing; one at the start holds the part
        // there, so no lead cuts into it.
        let tabs = CutOptions {
            tabs_enabled: true,
            tab_count: 1,
            ..LEADS
        };
        let cut = one(start, tabs);
        assert_eq!(cut[0], "G0X13.586Y8.586");
        assert_eq!(cut.iter().filter(|l| *l == "# breakPointStart").count(), 1);
        let mut held = document(vec![(square(10., 10., 10.), start)], tabs);
        held.processing_settings[0].hand_tabs = at(&held.shapes[0], start);
        let held = motion(&job(&held)).remove(0);
        assert_eq!(held[0], "G0X15Y10");
        assert_eq!(held.last().unwrap(), "# breakPointEnd");
        assert!(held.iter().all(|line| !line.contains("Y8.586")));
    }

    #[test]
    fn a_lead_that_reaches_another_object_is_reported() {
        let beside = |gap: f64, start| {
            let shapes = vec![
                (square(50., 50., 10.), start),
                (square(60. + gap, 50., 10.), None),
            ];
            document(shapes, LEADS)
        };
        // To the right, towards the other square 1 mm away.
        let near = job(&beside(1., Some((60., 55.))));
        assert_eq!(near.lead_crossings, [1]);
        assert!(job(&beside(5., Some((60., 55.)))).lead_crossings.is_empty());
        assert!(job(&beside(1., Some((50., 55.)))).lead_crossings.is_empty());
        // An engraving counts as well.
        let mut engraved = beside(1., Some((60., 55.)));
        engraved.processing_settings[1].active_operation = VectorOperation::Fill;
        let mut with_distance = context();
        with_distance.manual_distance_mm = Some(3.);
        let cut = prepare_planar_job(&engraved, with_distance).unwrap();
        assert_eq!(cut.lead_crossings, [1]);
        // On an edge two parts share there is no waste: the one that keeps the
        // edge is reported, the other starts without a lead.
        let mut shared = beside(0., Some((60., 55.)));
        shared.processing_settings[1].start_points = at(&shared.shapes[1], Some((60., 55.)));
        for assignment in &mut shared.processing_settings {
            assignment.cut.settings.cut_options.shared_edges_enabled = true;
        }
        let cut = job(&shared);
        assert_eq!(cut.shared_edges_mm, 10.);
        assert_eq!(cut.lead_crossings, [1]);
        assert_eq!(
            motion(&cut)[1],
            ["G0X60Y50", "G1X70Y50S10", "G1X70Y60", "G1X60Y60"]
        );
    }

    #[test]
    fn preview_and_the_planned_job_show_the_same_leads() {
        let source = document(
            vec![
                (square(50., 50., 40.), Some((70., 50.))),
                (square(60., 60., 10.), Some((65., 60.))),
            ],
            LEADS,
        );
        let ordinary = prepare_ordinary_planar_job(&source, context()).unwrap();
        for tip in ["G0X68.586Y48.586", "G1X71.414Y48.586", "G0X63.586Y61.414"] {
            assert!(ordinary.gcode.contains(tip), "{tip}");
        }
        let compiled = crate::processing::compile_processing_document(
            &source,
            PlanarTranslation::document_coordinates(),
        )
        .unwrap();
        let preview = crate::shared_edges::cut_preview(&compiled).unwrap();
        let line = &preview[0].cut[0];
        assert_eq!((line[0].x, line[0].y), (68.586, 48.586));
        let end = line.last().unwrap();
        assert_eq!((end.x, end.y), (71.414, 48.586));
    }
}
