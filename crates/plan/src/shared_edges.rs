//! Shared edges once: where an outline runs along another one cut with the same
//! operation and settings, only one of them is cut there. The artwork is never
//! changed; the job leaves the laser off along the repeated stretch.
//!
//! The outline of the object with the lowest ID keeps its edge, whatever order
//! the job runs in, so Preview and every way of preparing the job agree.
use crate::cut_path::{CutPath, cut_path, started};
use crate::job::PlanarJobError;
use crate::leads::{self, LeadReport};
use crate::model::{CutOptions, Point, ProcessSettings};
use crate::processing::{ProcessingDocumentPreview, ProcessingItem};
use lasercraft_model::layer_operations::operation_index;
use std::collections::HashMap;

/// One outline of an object, as the job will cut it before its Cut options.
#[derive(Clone, Copy)]
pub(crate) struct Outline<'a> {
    pub item: &'a ProcessingItem,
    pub contour: Option<u32>,
    pub points: &'a [Point],
}

/// A stretch of an outline, in mm along it, that a neighbour already cuts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shared {
    pub start: f64,
    pub end: f64,
    /// The nearest points of the neighbour, where the cut leaves this outline
    /// and comes back to it.
    pub from: Point,
    pub to: Point,
}

/// Lines further apart in direction than this (sine) are not the same edge.
const MAX_SINE: f64 = 0.2;
/// Shorter shared stretches are cut twice rather than broken out.
const MIN_LENGTH_MM: f64 = 1.0;
const CELL_MM: f64 = 2.0;
/// Bounds the search on artwork with very many overlapping lines.
const MAX_WORK: usize = 100_000_000;

/// How the job cuts one outline.
pub(crate) struct OutlineCut {
    /// An outline a neighbour cuts whole has no steps.
    pub path: CutPath,
    /// The edges left to a neighbour.
    pub shared: Vec<Vec<Point>>,
    pub leads: LeadReport,
}
impl OutlineCut {
    pub fn shared_mm(&self) -> f64 {
        let edges = self.shared.iter().flat_map(|piece| piece.windows(2));
        edges.map(|e| distance(e[0], e[1])).sum()
    }
}

/// The cut of every outline, in the order given. `engraved` are the boxes of
/// engraved objects, which leads look out for.
pub(crate) fn cut_paths(
    outlines: &[Outline],
    engraved: &[(u64, Vec<Point>)],
) -> Result<Vec<OutlineCut>, PlanarJobError> {
    let moved: Vec<Option<Vec<Point>>> = outlines
        .iter()
        .map(|o| started(o.item, o.contour, o.points))
        .collect();
    let outlines: Vec<Outline> = outlines
        .iter()
        .zip(&moved)
        .map(|(outline, moved)| Outline {
            points: moved.as_deref().unwrap_or(outline.points),
            ..*outline
        })
        .collect();
    let mut cuts = outlines
        .iter()
        .zip(shared_stretches(&outlines)?)
        .map(|(outline, shared)| {
            Ok(OutlineCut {
                path: cut_path(outline.item, outline.contour, outline.points, &shared)?,
                shared: shared
                    .iter()
                    .map(|s| stretch_points(outline.points, s.start, s.end))
                    .collect(),
                leads: LeadReport::default(),
            })
        })
        .collect::<Result<Vec<_>, PlanarJobError>>()?;
    if cuts.iter().any(|cut| cut.path.leads.is_some()) {
        let areas = leads::areas(&outlines, engraved);
        for (outline, cut) in outlines.iter().zip(&mut cuts) {
            cut.leads = leads::add_leads(outline, &mut cut.path, &areas);
        }
    }
    Ok(cuts)
}

/// What one object really cuts, for a preview.
pub struct CutPreview {
    pub object_id: u64,
    /// Lines followed with the laser on, in order.
    pub cut: Vec<Vec<Point>>,
    /// Edges left to a neighbour.
    pub shared: Vec<Vec<Point>>,
    /// Leads that reach another object.
    pub crossing_leads: Vec<[Point; 2]>,
    /// Leads shortened or left out for lack of room.
    pub shortened_leads: usize,
}

/// The lines the job for `document` burns, with every Cut option applied.
pub fn cut_preview(
    document: &ProcessingDocumentPreview,
) -> Result<Vec<CutPreview>, PlanarJobError> {
    cut_lines(&document.items, &document.fill_items)
}

/// The same for the vector objects of a job that engraves pictures too.
pub fn cut_lines(
    items: &[ProcessingItem],
    fills: &[crate::vector_fill::FillItem],
) -> Result<Vec<CutPreview>, PlanarJobError> {
    let outlines: Vec<Outline> = items.iter().flat_map(item_outlines).collect();
    let engraved: Vec<_> = fills
        .iter()
        .filter_map(|fill| {
            let powered = |m: &&crate::vector_fill::FillMove| {
                m.phase == crate::vector_fill::FillPhase::Powered
            };
            let points = fill.moves.iter().filter(powered).map(|m| m.destination_mm);
            Some((fill.source_id, leads::boxed(points)?))
        })
        .collect();
    let mut paths = cut_paths(&outlines, &engraved)?
        .into_iter()
        .zip(&outlines)
        .peekable();
    let mut previews = Vec::with_capacity(items.len());
    for item in items {
        let mut preview = CutPreview {
            object_id: item.source.id(),
            cut: Vec::new(),
            shared: Vec::new(),
            crossing_leads: Vec::new(),
            shortened_leads: 0,
        };
        while let Some((cut, _)) = paths.next_if(|(_, outline)| std::ptr::eq(outline.item, item)) {
            preview.cut.extend(
                cut.path
                    .burned(item.settings.cut_options.tab_power_percent > 0.0),
            );
            preview.shared.extend(cut.shared);
            preview.crossing_leads.extend(cut.leads.crossing);
            preview.shortened_leads += cut.leads.shortened;
        }
        previews.push(preview);
    }
    Ok(previews)
}

/// The outlines of `item`, by contour.
pub(crate) fn item_outlines(item: &ProcessingItem) -> Vec<Outline<'_>> {
    match &item.contours {
        Some(contours) => contours
            .iter()
            .map(|c| Outline {
                item,
                contour: Some(c.contour_index),
                points: &c.emitted_points,
            })
            .collect(),
        None => vec![Outline {
            item,
            contour: None,
            points: &item.emitted_points,
        }],
    }
}

/// The option is on and can work: a kerf offset moves the two cuts apart.
fn applies(options: &CutOptions) -> bool {
    options.shared_edges_enabled && !(options.kerf_enabled && options.kerf_distance_mm != 0.0)
}

fn shared_stretches(outlines: &[Outline]) -> Result<Vec<Vec<Shared>>, PlanarJobError> {
    let mut result = vec![Vec::new(); outlines.len()];
    // Only outlines with one operation and exactly the same settings share.
    let mut groups: HashMap<String, (ProcessSettings, Vec<usize>)> = HashMap::new();
    for (index, outline) in outlines.iter().enumerate() {
        let settings = outline.item.settings;
        if applies(&settings.cut_options) {
            groups
                // Two operations of a layer never share: both were asked for.
                .entry(format!(
                    "{:?} {} {settings:?}",
                    outline.item.mode,
                    operation_index(outline.item.source.id())
                ))
                .or_insert((settings, Vec::new()))
                .1
                .push(index);
        }
    }
    let mut work = 0;
    for (settings, mut members) in groups.into_values() {
        if members.len() < 2 {
            continue;
        }
        members.sort_by_key(|&i| (outlines[i].item.source.id(), outlines[i].contour, i));
        let mut kept = Kept::new(settings.cut_options.shared_edge_tolerance_mm);
        for index in members {
            let Outline { item, points, .. } = outlines[index];
            let shared = kept.shared(points, &mut work);
            kept.insert(points, &shared, &mut work);
            if work > MAX_WORK {
                return Err(PlanarJobError::SharedEdgesTooDetailed {
                    object_id: item.source.id(),
                });
            }
            result[index] = shared;
        }
    }
    Ok(result)
}

/// The lines cut so far, in a grid of square cells.
struct Kept {
    tolerance: f64,
    lines: Vec<(Point, Point)>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl Kept {
    fn new(tolerance: f64) -> Self {
        Self {
            tolerance,
            lines: Vec::new(),
            cells: HashMap::new(),
        }
    }

    /// The stretches of `points` that run along lines already cut.
    fn shared(&self, points: &[Point], work: &mut usize) -> Vec<Shared> {
        let mut found: Vec<Shared> = Vec::new();
        let mut near: Vec<u32> = Vec::new();
        let mut at = 0.0;
        for edge in points.windows(2) {
            let length = distance(edge[0], edge[1]);
            near.clear();
            for cell in cells(edge[0], edge[1], 0.0) {
                near.extend(self.cells.get(&cell).into_iter().flatten());
                *work += 1;
            }
            *work += near.len();
            if *work > MAX_WORK {
                return Vec::new();
            }
            near.sort_unstable();
            near.dedup();
            found.extend(near.iter().filter_map(|&line| {
                let shared = overlap(edge, self.lines[line as usize], self.tolerance)?;
                Some(Shared {
                    start: at + shared.start,
                    end: at + shared.end,
                    ..shared
                })
            }));
            at += length;
        }
        let closed = crate::cut_path::closed(points);
        merge(found, at, closed, self.tolerance)
    }

    /// Add what is cut of `points`: all of it but the shared stretches.
    fn insert(&mut self, points: &[Point], shared: &[Shared], work: &mut usize) {
        let total: f64 = points.windows(2).map(|e| distance(e[0], e[1])).sum();
        let mut from = 0.0;
        for (start, end) in shared
            .iter()
            .map(|s| (s.start, s.end))
            .chain(std::iter::once((total, total)))
        {
            if start > from {
                for edge in stretch_points(points, from, start).windows(2) {
                    let line = self.lines.len() as u32;
                    self.lines.push((edge[0], edge[1]));
                    for cell in cells(edge[0], edge[1], self.tolerance) {
                        self.cells.entry(cell).or_default().push(line);
                        *work += 1;
                    }
                    if *work > MAX_WORK {
                        return;
                    }
                }
            }
            from = end;
        }
    }
}

fn distance(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

/// The cells a line crosses, widened by `pad`.
fn cells(a: Point, b: Point, pad: f64) -> impl Iterator<Item = (i32, i32)> {
    let (a, b) = if a.x <= b.x { (a, b) } else { (b, a) };
    let cell = |v: f64| (v / CELL_MM).floor() as i32;
    let slope = (b.y - a.y) / (b.x - a.x);
    (cell(a.x - pad)..=cell(b.x + pad)).flat_map(move |column| {
        let y_at = |x: f64| {
            if slope.is_finite() {
                a.y + (x.clamp(a.x, b.x) - a.x) * slope
            } else {
                a.y
            }
        };
        let left = f64::from(column) * CELL_MM - pad;
        let (y0, y1) = if slope.is_finite() {
            (y_at(left), y_at(left + CELL_MM + 2.0 * pad))
        } else {
            (a.y, b.y)
        };
        (cell(y0.min(y1) - pad)..=cell(y0.max(y1) + pad)).map(move |row| (column, row))
    })
}

/// The part of `edge` that runs beside `line`, within `tolerance` of it.
fn overlap(edge: &[Point], (a, b): (Point, Point), tolerance: f64) -> Option<Shared> {
    let (length, line_length) = (distance(edge[0], edge[1]), distance(a, b));
    if length <= 0.0 || line_length <= 0.0 {
        return None;
    }
    let v = (
        (edge[1].x - edge[0].x) / length,
        (edge[1].y - edge[0].y) / length,
    );
    let u = ((b.x - a.x) / line_length, (b.y - a.y) / line_length);
    let (sine, cosine) = (u.0 * v.1 - u.1 * v.0, u.0 * v.0 + u.1 * v.1);
    if sine.abs() > MAX_SINE {
        return None;
    }
    let (dx, dy) = (edge[0].x - a.x, edge[0].y - a.y);
    // Distance from the line, and position along it, at `t` mm along the edge.
    let (away, along) = (u.0 * dy - u.1 * dx, u.0 * dx + u.1 * dy);
    // Rounded coordinates may sit half a micrometre past the tolerance.
    let reach = tolerance + 1e-6;
    let within = |value: f64, rate: f64, low: f64, high: f64| {
        if rate.abs() < 1e-12 {
            return (low..=high)
                .contains(&value)
                .then_some((f64::NEG_INFINITY, f64::INFINITY));
        }
        let (p, q) = ((low - value) / rate, (high - value) / rate);
        Some((p.min(q), p.max(q)))
    };
    let (t0, t1) = within(away, sine, -reach, reach)?;
    let (s0, s1) = within(along, cosine, 0.0, line_length)?;
    let (start, end) = (t0.max(s0).max(0.0), t1.min(s1).min(length));
    if end - start <= 1e-6 {
        return None;
    }
    let beside = |t: f64| {
        let along = along + t * cosine;
        Point {
            x: a.x + u.0 * along,
            y: a.y + u.1 * along,
        }
    };
    Some(Shared {
        start,
        end,
        from: beside(start),
        to: beside(end),
    })
}

/// Join stretches that touch, or that only a corner of offset lines keeps
/// apart, and drop the short ones.
fn merge(mut found: Vec<Shared>, total: f64, closed: bool, tolerance: f64) -> Vec<Shared> {
    found.sort_by(|a, b| a.start.total_cmp(&b.start));
    let corner = 2.0 * tolerance + 1e-6;
    let mut merged: Vec<Shared> = Vec::new();
    for next in found {
        match merged.last_mut() {
            Some(last) if next.start <= last.end + corner => {
                if next.end > last.end {
                    (last.end, last.to) = (next.end, next.to);
                }
            }
            _ => merged.push(next),
        }
    }
    let Some((first, last)) = merged.first().copied().zip(merged.last().copied()) else {
        return merged;
    };
    let around = first.start + (total - last.end);
    // On a closed outline the first and the last stretch may be one.
    let mut joined = 0.0;
    if closed && around <= corner {
        let count = merged.len();
        merged[0].start = 0.0;
        merged[count - 1].end = total;
        joined = first.end + (total - last.start);
    } else if !closed {
        let count = merged.len();
        if first.start <= tolerance {
            merged[0].start = 0.0;
        }
        if total - last.end <= tolerance {
            merged[count - 1].end = total;
        }
    }
    merged.retain(|s| {
        let length = if joined > 0.0 && (s.start == 0.0 || s.end == total) {
            joined
        } else {
            s.end - s.start
        };
        length >= MIN_LENGTH_MM.min(total * 0.999)
    });
    merged
}

/// The points of an outline from `start` to `end` mm along it.
fn stretch_points(points: &[Point], start: f64, end: f64) -> Vec<Point> {
    let mut piece = Vec::new();
    let mut at = 0.0;
    for edge in points.windows(2) {
        let length = distance(edge[0], edge[1]);
        let (from, to) = (start.max(at), end.min(at + length));
        if to > from {
            let point = |s: f64| {
                let t = (s - at) / length;
                Point {
                    x: edge[0].x + (edge[1].x - edge[0].x) * t,
                    y: edge[0].y + (edge[1].y - edge[0].y) * t,
                }
            };
            if piece.is_empty() {
                piece.push(point(from));
            }
            piece.push(point(to));
        }
        at += length;
    }
    piece
}

#[cfg(test)]
mod tests {
    use crate::job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, PreparedPlanarJob,
        prepare_ordinary_planar_job, prepare_planar_job,
    };
    use crate::material_context::VectorOperation;
    use crate::model::{CutOptions, Document, Point, Shape};
    use crate::score::PlanarTranslation;

    const SHARED: CutOptions = CutOptions {
        shared_edges_enabled: true,
        ..CutOptions::OFF
    };

    fn square(x: f64, y: f64, width: f64, height: f64) -> Shape {
        Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 0,
            x,
            y,
            width,
            height,
        }
    }

    fn line(points: &[(f64, f64)]) -> Shape {
        Shape::Path {
            id: 0,
            points: points.iter().map(|&(x, y)| Point { x, y }).collect(),
            transform: Default::default(),
        }
    }

    fn circle(x: f64, y: f64, radius: f64) -> Shape {
        Shape::Ellipse {
            id: 0,
            radius_x: radius,
            radius_y: radius,
            transform: crate::curves::CurveTransform {
                translate_x: x,
                translate_y: y,
                ..Default::default()
            },
        }
    }

    fn document(shapes: Vec<Shape>, options: CutOptions) -> Document {
        let mut document = Document::default();
        for (mut shape, id) in shapes.into_iter().zip(1..) {
            shape.set_id(id);
            document.shapes.push(shape);
            let mut assignment = crate::material_context::VectorAssignment::defaults(id);
            assignment.active_operation = VectorOperation::Cut;
            assignment.cut.settings.cut_options = options;
            document.processing_settings.push(assignment);
        }
        document
    }

    fn context() -> PlanarJobContext {
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(3.0),
        }
    }

    fn job(document: &Document) -> PreparedPlanarJob {
        prepare_planar_job(document, context()).unwrap()
    }

    /// The motion of each vector block.
    fn blocks(gcode: &str) -> Vec<String> {
        gcode
            .split("\"useOffset\":true}\n")
            .skip(1)
            .map(|block| block.split("# motion_end").next().unwrap().to_owned())
            .collect()
    }

    type Line = ((f64, f64), (f64, f64));

    /// Every move with the laser on.
    fn burned(gcode: &str) -> Vec<Line> {
        let (mut at, mut power) = ((0., 0.), 0.);
        let mut lines = Vec::new();
        for text in gcode
            .lines()
            .filter(|l| l.starts_with("G0X") || l.starts_with("G1X"))
        {
            let value = |axis: char| {
                let rest = &text[text.find(axis)? + 1..];
                let end = rest
                    .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                    .unwrap_or(rest.len());
                rest[..end].parse::<f64>().ok()
            };
            let to = (value('X').unwrap(), value('Y').unwrap());
            power = value('S').unwrap_or(power);
            if text.starts_with("G1") && power > 0. {
                lines.push((at, to));
            }
            at = to;
        }
        lines
    }

    fn length(lines: &[Line]) -> f64 {
        lines
            .iter()
            .map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1))
            .sum()
    }

    fn distance(p: (f64, f64), (a, b): Line) -> f64 {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let square = dx * dx + dy * dy;
        let t = if square > 0. {
            (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / square).clamp(0., 1.)
        } else {
            0.
        };
        (a.0 + dx * t - p.0).hypot(a.1 + dy * t - p.1)
    }

    /// Nothing of the artwork goes uncut: each point of what the job burns
    /// without the option is burned, or has a burned line within `reach`.
    fn assert_covered(shapes: Vec<Shape>, options: CutOptions, reach: f64) {
        let whole = burned(&job(&document(shapes.clone(), CutOptions::OFF)).gcode);
        let shared = burned(&job(&document(shapes, options)).gcode);
        for &(a, b) in &whole {
            let steps = ((b.0 - a.0).hypot(b.1 - a.1) / 0.1).ceil().max(1.) as usize;
            for k in 0..=steps {
                let t = k as f64 / steps as f64;
                let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                let near = shared
                    .iter()
                    .map(|&l| distance(p, l))
                    .fold(f64::MAX, f64::min);
                assert!(near <= reach, "{p:?} is {near} mm from the nearest cut");
            }
        }
    }

    #[test]
    fn two_squares_side_by_side_cut_their_common_edge_once() {
        let shapes = vec![square(10., 10., 10., 10.), square(20., 10., 10., 10.)];
        let source = document(shapes.clone(), SHARED);
        let before = source.clone();
        let job = job(&source);
        assert_eq!(source, before);
        assert_eq!(
            blocks(&job.gcode),
            [
                "G0X10Y10\nG0Z3.000\nG0X10Y10\nG1X20Y10S10F960\nG1X20Y20\nG1X10Y20\nG1X10Y10\n",
                "G0X20Y10\nG0Z3.000\nG0X20Y10\nG1X30Y10S10F960\nG1X30Y20\nG1X20Y20\n",
            ]
        );
        assert_eq!(job.shared_edges_mm, 10.);
        assert_covered(shapes, SHARED, 1e-9);
    }

    /// Parts 0.05 mm apart: the second cut runs on to the first one's line at
    /// both ends, so no 0.05 mm bridge holds the part.
    #[test]
    fn edges_within_the_tolerance_are_joined_to_the_line_that_is_cut() {
        let shapes = vec![square(10., 10., 10., 10.), square(20.05, 10., 10., 10.)];
        assert_eq!(
            blocks(&job(&document(shapes.clone(), SHARED)).gcode)[1],
            "G0X20Y10\nG0Z3.000\nG0X20Y10\nG1X20.05Y10S10F960\nG1X30.05Y10\nG1X30.05Y20\nG1X20.05Y20\nG1X20Y20\n"
        );
        // Swapped, the shared edge is in the middle of the later outline.
        let swapped = vec![shapes[1].clone(), shapes[0].clone()];
        assert_eq!(
            blocks(&job(&document(swapped, SHARED)).gcode)[1],
            "G0X10Y10\nG0Z3.000\nG0X10Y10\nG1X20Y10S10F960\nG1X20.05Y10\nG0X20.05Y20\nG1X20Y20S10F960\nG1X10Y20\nG1X10Y10\n"
        );
        // Further apart than the tolerance they are two cuts.
        let apart = vec![square(10., 10., 10., 10.), square(20.15, 10., 10., 10.)];
        assert_eq!(
            job(&document(apart.clone(), SHARED)).gcode,
            job(&document(apart.clone(), CutOptions::OFF)).gcode
        );
        let wider = CutOptions {
            shared_edge_tolerance_mm: 0.2,
            ..SHARED
        };
        assert_eq!(job(&document(apart, wider)).shared_edges_mm, 10.);
    }

    #[test]
    fn only_the_common_part_of_an_edge_is_left_out() {
        let shapes = vec![square(10., 10., 10., 10.), square(20., 5., 10., 20.)];
        assert_eq!(
            blocks(&job(&document(shapes.clone(), SHARED)).gcode)[1],
            "G0X20Y5\nG0Z3.000\nG0X20Y5\nG1X30Y5S10F960\nG1X30Y25\nG1X20Y25\nG1X20Y20\nG0X20Y10\nG1X20Y5S10F960\n"
        );
        assert_covered(shapes, SHARED, 1e-9);
    }

    #[test]
    fn a_copy_on_top_is_not_cut_and_lines_share_too() {
        let same = vec![square(10., 10., 10., 10.); 2];
        let twice = job(&document(same, SHARED));
        assert_eq!(blocks(&twice.gcode).len(), 1);
        assert_eq!(twice.shared_edges_mm, 40.);
        assert_eq!(length(&burned(&twice.gcode)), 40.);
        // An open line along the square, drawn the other way and longer.
        let shapes = vec![square(10., 10., 10., 10.), line(&[(25., 20.), (5., 20.)])];
        assert_eq!(
            blocks(&job(&document(shapes, SHARED)).gcode)[1],
            "G0X25Y20\nG0Z3.000\nG0X25Y20\nG1X20Y20S10F960\nG0X10Y20\nG1X5Y20S10F960\n"
        );
        // Crossing lines share nothing.
        let cross = vec![
            line(&[(10., 10.), (30., 30.)]),
            line(&[(10., 30.), (30., 10.)]),
        ];
        assert_eq!(job(&document(cross, SHARED)).shared_edges_mm, 0.);
    }

    #[test]
    fn kerf_other_settings_and_other_operations_keep_every_line() {
        let shapes = || vec![square(10., 10., 10., 10.), square(20., 10., 10., 10.)];
        let kerf = CutOptions {
            kerf_enabled: true,
            kerf_distance_mm: 0.1,
            ..CutOptions::OFF
        };
        let shared_kerf = CutOptions {
            shared_edges_enabled: true,
            ..kerf
        };
        assert_eq!(
            job(&document(shapes(), shared_kerf)).gcode,
            job(&document(shapes(), kerf)).gcode
        );
        type Edit = fn(&mut crate::material_context::VectorAssignment);
        let edits: [Edit; 5] = [
            |a| a.cut.settings.power_percent = 2.,
            |a| a.cut.settings.speed_mm_s = 8.,
            |a| a.cut.settings.passes = 2,
            |a| a.cut.settings.cut_options = CutOptions::OFF,
            |a| {
                a.active_operation = VectorOperation::Score;
                a.score.settings = a.cut.settings;
            },
        ];
        for edit in edits {
            let mut source = document(shapes(), SHARED);
            edit(&mut source.processing_settings[1]);
            let job = job(&source);
            assert_eq!(job.shared_edges_mm, 0.);
            assert_eq!(length(&burned(&job.gcode)) % 40., 0.);
            assert!(length(&burned(&job.gcode)) >= 80.);
        }
        // Two Scores with the same settings do share.
        let mut scores = document(shapes(), SHARED);
        for assignment in &mut scores.processing_settings {
            assignment.active_operation = VectorOperation::Score;
            assignment.score.settings = assignment.cut.settings;
        }
        assert_eq!(job(&scores).shared_edges_mm, 10.);
    }

    /// The kept outline's own tabs and gaps stay on the common edge; the other
    /// outline's tabs elsewhere are untouched.
    #[test]
    fn tabs_perforation_overcut_and_passes_work_with_shared_edges() {
        let shapes = vec![square(10., 10., 12., 8.), square(22., 10., 12., 8.)];
        let options = CutOptions {
            perforation_enabled: true,
            perforation_cut_mm: 3.,
            perforation_skip_mm: 2.,
            ..SHARED
        };
        let source = document(shapes.clone(), options);
        let motion = blocks(&job(&source).gcode);
        // The first square is perforated whole: 13..16 is cut on x = 22. The
        // second stops where the common edge begins, at 32 of 40 mm.
        assert!(
            motion[0].contains("G0X22Y13\nG1X22Y16S10F960\n"),
            "{}",
            motion[0]
        );
        assert!(
            motion[1].ends_with("G0X29Y18\nG1X26Y18S10F960\nG0X24Y18\nG1X22Y18S10F960\n"),
            "{}",
            motion[1]
        );
        let options = CutOptions {
            tabs_enabled: true,
            tab_count: 1,
            tab_size_mm: 2.,
            tabs_avoid_corners: false,
            overcut_enabled: true,
            overcut_mm: 1.,
            ..SHARED
        };
        let mut source = document(shapes, options);
        for assignment in &mut source.processing_settings {
            assignment.cut.settings.passes = 2;
        }
        // One tab 19..21 mm round at no power, then 1 mm of overcut past the
        // skipped edge; both passes alike.
        let motion = blocks(&job(&source).gcode);
        let pass = |power| {
            format!(
                "G0X22Y10\nG1X34Y10{power}\nG1X34Y17\n# breakPointStart\nG0X34Y17\nG1X34Y18S0F960\nG1X33Y18\n# breakPointEnd\nG0X33Y18\nG1X22Y18S10F960\nG0X22Y10\nG1X23Y10S10F960\n"
            )
        };
        assert_eq!(
            motion[1],
            format!("G0X22Y10\nG0Z3.000\n{}{}", pass("S10F960"), pass(""))
        );
    }

    #[test]
    fn curves_and_dense_layouts_stay_covered() {
        // Coincident circles are one; nearly touching ones share a short arc.
        let twice = job(&document(vec![circle(50., 50., 20.); 2], SHARED));
        assert_eq!(blocks(&twice.gcode).len(), 1);
        for (dx, tolerance) in [(0.05, 0.1), (0.3, 0.1), (0.3, 1.), (40., 0.1), (40.1, 0.5)] {
            let options = CutOptions {
                shared_edge_tolerance_mm: tolerance,
                ..SHARED
            };
            assert_covered(
                vec![circle(50., 50., 20.), circle(50. + dx, 50., 20.)],
                options,
                2. * tolerance + 0.001,
            );
        }
        // A 6 × 6 sheet of 10 mm squares: 84 edges instead of 144.
        let sheet: Vec<_> = (0..36)
            .map(|k| {
                square(
                    10. + f64::from(k % 6) * 10.,
                    10. + f64::from(k / 6) * 10.,
                    10.,
                    10.,
                )
            })
            .collect();
        let job = job(&document(sheet.clone(), SHARED));
        assert!((length(&burned(&job.gcode)) - 840.).abs() < 1e-6);
        assert!((job.shared_edges_mm - 600.).abs() < 1e-6);
        assert_covered(sheet, SHARED, 1e-9);
    }

    /// Both ways of ordering a job, and the editor's preview, cut the same.
    #[test]
    fn every_route_cuts_the_same_lines() {
        let sheet: Vec<_> = (0..9)
            .map(|k| {
                square(
                    100. - f64::from(k % 3) * 20.,
                    10. + f64::from(k / 3) * 15.,
                    20.,
                    15.,
                )
            })
            .collect();
        let source = document(sheet, SHARED);
        let sorted = |lines: Vec<Line>| {
            let mut lines: Vec<Line> = lines
                .into_iter()
                .map(|(a, b)| if a <= b { (a, b) } else { (b, a) })
                .collect();
            lines.sort_by(|a, b| a.partial_cmp(b).unwrap());
            lines
        };
        let plain = sorted(burned(&job(&source).gcode));
        let ordinary = prepare_ordinary_planar_job(&source, context()).unwrap();
        assert!(ordinary.processing.vector_execution_plan.is_some());
        assert_eq!(sorted(burned(&ordinary.gcode)), plain);
        let compiled = crate::processing::compile_processing_document(
            &source,
            PlanarTranslation::document_coordinates(),
        )
        .unwrap();
        let preview = super::cut_preview(&compiled).unwrap();
        let drawn = preview
            .iter()
            .flat_map(|p| &p.cut)
            .flat_map(|line| line.windows(2))
            .map(|e| ((e[0].x, e[0].y), (e[1].x, e[1].y)))
            .collect();
        assert_eq!(sorted(drawn), plain);
        let removed: f64 = preview
            .iter()
            .flat_map(|p| &p.shared)
            .flat_map(|line| line.windows(2))
            .map(|e| super::distance(e[0], e[1]))
            .sum();
        assert!((removed - ordinary.shared_edges_mm).abs() < 1e-6);
    }

    #[test]
    fn dense_outlines_are_compared_quickly() {
        let n = 32_768;
        let dense = |shift: f64| {
            let points: Vec<_> = (0..=n)
                .map(|k| {
                    let angle = f64::from(k % n) * std::f64::consts::TAU / f64::from(n);
                    (150. + 100. * angle.cos() + shift, 150. + 100. * angle.sin())
                })
                .collect();
            line(&points)
        };
        let source = document(vec![dense(0.), dense(0.02)], SHARED);
        let started = std::time::Instant::now();
        let job = job(&source);
        assert!(
            started.elapsed().as_secs_f64() < 5.,
            "{:?}",
            started.elapsed()
        );
        assert_eq!(blocks(&job.gcode).len(), 1);
    }
}
