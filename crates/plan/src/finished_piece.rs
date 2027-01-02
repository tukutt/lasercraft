//! The sheet as the job leaves it, for a picture of the finished piece: which
//! parts the cuts free, and what the laser marks on the surface, in the order
//! of the job. It is worked out from the very paths the job sends, and it is
//! only an illustration: whether a cut goes through depends on the material.
use crate::engraving_geometry::{contains_point, point_bounds};
use crate::job::{JobStep, PlanarJobError, checked_cuts, job_steps};
use crate::model::{Document, Point, ProcessingDocumentOrdering, ProcessingMode};
use crate::prepared_processing::{PreparedItem, PreparedRasterItem};
use crate::processing::ProcessingError;
use crate::raster_scan::{RasterScanPhase, RasterScanRecord};
use crate::score::PlanarTranslation;
use crate::shared_edges::item_outlines;
use crate::vector_fill::FillPhase;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::stroke::offset::StrokeOffset;
use i_overlay::mesh::float::style::{OutlineStyle, StrokeStyle};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};

/// How wide a cut is taken to be, in mm: about what the 20 W laser leaves.
pub const SLIT_MM: f64 = 0.1;
/// Bits thinner than this between two cuts are burnt away.
const DUST_MM: f64 = 0.05;
/// Above this many cut edges the parts are not worked out.
pub const MAX_CUT_EDGES: usize = 400_000;
/// The marked surface is at most this many pixels wide and high.
const MAX_PIXELS: f64 = 3072.0;
const PIXELS_PER_MM: f64 = 16.0;
/// A scored line is drawn at least this wide, in mm.
const LINE_MM: f64 = 0.3;
const CELL_MM: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartKind {
    /// What is left of the sheet round the parts.
    Leftover,
    Part,
    /// Waste from inside a part.
    Offcut,
}

/// A piece of the sheet that nothing holds to the others.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub kind: PartKind,
    /// Its closed outline, without a repeated end point.
    pub outline: Vec<Point>,
    /// The openings inside it. Cuts that free nothing are openings too.
    pub openings: Vec<Vec<Point>>,
    /// The piece it lies in until it is freed; `None` for the sheet itself.
    pub inside: Option<usize>,
    /// Which of that piece's openings it leaves, alone or with others.
    pub opening: Option<usize>,
    /// How far into the job it comes free, from 0 to 1.
    pub freed: f64,
    pub area_mm2: f64,
}

/// A part that tabs or perforation gaps still hold.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldPart {
    pub outline: Vec<Point>,
    pub openings: Vec<Vec<Point>>,
    /// The piece it is still a part of.
    pub held_by: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MarkKind {
    Engraved,
    Scored,
    Cut,
    Image,
}

/// The top of the sheet after the job, as pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    /// Left and top, in mm.
    pub origin: [f64; 2],
    pub pixels_per_mm: f64,
    pub width: usize,
    pub height: usize,
    /// 0 is untouched. Indicative: it follows the power, not the material.
    pub ink: Vec<u8>,
    /// How far into the job the pixel is reached: 1 to 65535.
    pub when: Vec<u16>,
    /// A `MarkKind`.
    pub kind: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FinishedPiece {
    /// The untouched sheet.
    pub sheet: Vec<Point>,
    /// The leftover sheet is the first.
    pub parts: Vec<Part>,
    pub held: Vec<HeldPart>,
    pub surface: Surface,
    /// Some of the job is beside the sheet.
    pub beside_sheet: bool,
    /// The job's own order is chosen later; document order is shown.
    pub order_unknown: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum FinishedPieceError {
    #[error("Cancelled")]
    Cancelled,
    #[error("The sheet needs a width and a height")]
    Sheet,
    #[error("This design has too many cut lines for the 3D view")]
    TooDetailed,
    #[error(transparent)]
    Job(#[from] PlanarJobError),
}

/// A cut line and when the job is done with it, in mm of the job.
struct Cut {
    points: Vec<Point>,
    starts: f64,
    passes: f64,
}

/// A mark with the laser on between two points.
struct Mark {
    from: Point,
    to: Point,
    width: f64,
    ink: u8,
    kind: MarkKind,
    starts: f64,
}

#[derive(Default)]
struct Work {
    cuts: Vec<Cut>,
    /// The same cuts as if no tab or gap held anything.
    whole: Vec<Vec<Point>>,
    marks: Vec<Mark>,
    total: f64,
}

fn distance(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

fn length(points: &[Point]) -> f64 {
    points.windows(2).map(|e| distance(e[0], e[1])).sum()
}

fn ink(power_percent: f64) -> u8 {
    (70.0 + power_percent.clamp(0.0, 100.0) * 1.3) as u8
}

impl FinishedPiece {
    /// What the job for `document` makes of `sheet`, a closed outline without
    /// a repeated end point. `cancel` stops the work early.
    pub fn new(
        document: &Document,
        sheet: &[Point],
        cancel: &AtomicBool,
    ) -> Result<Self, FinishedPieceError> {
        let go_on = || {
            if cancel.load(Ordering::Relaxed) {
                Err(FinishedPieceError::Cancelled)
            } else {
                Ok(())
            }
        };
        if sheet.len() < 3 || area(sheet) <= 0.0 {
            return Err(FinishedPieceError::Sheet);
        }
        let order_unknown =
            document.processing_ordering == ProcessingDocumentOrdering::AutoContainedNearby;
        let mut plain;
        let document = if order_unknown {
            plain = document.clone();
            plain.processing_ordering = ProcessingDocumentOrdering::DocumentOrder;
            &plain
        } else {
            document
        };
        let mut work = match work(document) {
            Err(FinishedPieceError::Job(
                PlanarJobError::EmptyDocument
                | PlanarJobError::Processing(ProcessingError::NothingOnBed),
            )) => Work::default(),
            work => work?,
        };
        go_on()?;
        let edges: usize = work.cuts.iter().map(|cut| cut.points.len()).sum();
        if edges > MAX_CUT_EDGES {
            return Err(FinishedPieceError::TooDetailed);
        }
        let mut sheet_ring = sheet.to_vec();
        sheet_ring.push(sheet[0]);
        let beside = |p: &Point| !contains_point(&sheet_ring, *p);
        let beside_sheet = work.cuts.iter().any(|cut| cut.points.iter().any(beside))
            || work.marks.iter().any(|m| beside(&m.from) || beside(&m.to));
        let burned: Vec<&[Point]> = work.cuts.iter().map(|cut| cut.points.as_slice()).collect();
        let pieces = split(sheet, &burned);
        go_on()?;
        let whole: Vec<&[Point]> = work.whole.iter().map(Vec::as_slice).collect();
        let closed = if whole == burned {
            None
        } else {
            Some(split(sheet, &whole))
        };
        go_on()?;
        let mut parts = sorted_parts(sheet, pieces);
        let near = Cuts::new(&work.cuts);
        for (index, part) in parts.iter_mut().enumerate() {
            go_on()?;
            if index > 0 {
                part.freed =
                    (near.freed(&part.outline) / work.total.max(f64::MIN_POSITIVE)).min(1.0);
            }
        }
        let held = closed.map_or_else(Vec::new, |closed| held_parts(&parts, closed));
        go_on()?;
        for cut in &work.cuts {
            let mut at = cut.starts;
            for edge in cut.points.windows(2) {
                work.marks.push(Mark {
                    from: edge[0],
                    to: edge[1],
                    width: LINE_MM,
                    ink: 235,
                    kind: MarkKind::Cut,
                    starts: at,
                });
                at += distance(edge[0], edge[1]);
            }
        }
        let surface = Surface::new(&work.marks, work.total, MAX_PIXELS, cancel);
        go_on()?;
        Ok(Self {
            sheet: sheet.to_vec(),
            parts,
            held,
            surface,
            beside_sheet,
            order_unknown,
        })
    }

    /// The outlines to draw for each part that is free at `progress`, by part:
    /// what is freed later is still in the piece it comes from.
    pub fn at(&self, progress: f64) -> Vec<(usize, Vec<Vec<Point>>)> {
        let free = |index: usize| index == 0 || self.parts[index].freed <= progress;
        let mut solids: Vec<(usize, Vec<Vec<Point>>)> = Vec::new();
        let mut places = HashMap::new();
        for index in (0..self.parts.len()).filter(|&index| free(index)) {
            places.insert(index, solids.len());
            let outline = if index == 0 {
                &self.sheet
            } else {
                &self.parts[index].outline
            };
            solids.push((index, vec![outline.clone()]));
        }
        // By opening, as neighbours leave one opening together.
        let mut openings: BTreeMap<(usize, Option<usize>), Vec<usize>> = BTreeMap::new();
        for (index, part) in self.parts.iter().enumerate() {
            if let Some(inside) = part.inside {
                openings
                    .entry((inside, part.opening))
                    .or_default()
                    .push(index);
            }
        }
        for ((inside, opening), members) in openings {
            let mut owner = Some(inside);
            while let Some(part) = owner.filter(|&part| !free(part)) {
                owner = self.parts[part].inside;
            }
            let Some(&place) = owner.and_then(|owner| places.get(&owner)) else {
                continue;
            };
            let freed: Vec<&[Point]> = members
                .iter()
                .filter(|&&index| free(index))
                .map(|&index| self.parts[index].outline.as_slice())
                .collect();
            let whole = opening.and_then(|opening| self.parts[inside].openings.get(opening));
            match whole {
                Some(ring) if freed.len() == members.len() => solids[place].1.push(ring.clone()),
                _ if freed.len() > 1 => solids[place].1.extend(joined(&freed)),
                _ => solids[place]
                    .1
                    .extend(freed.iter().map(|ring| ring.to_vec())),
            }
        }
        solids
    }

    pub fn count(&self, kind: PartKind) -> usize {
        self.parts.iter().filter(|part| part.kind == kind).count()
    }
}

/// Everything the job makes, in its order: every tool's layers in turn.
fn work(document: &Document) -> Result<Work, FinishedPieceError> {
    let mut work = Work::default();
    let runs = document.tool_runs();
    if runs.is_empty() {
        return Err(PlanarJobError::EmptyDocument.into());
    }
    for run in &runs {
        let only = document.for_runs(std::slice::from_ref(run));
        if run.tool.is_laser() {
            match laser_work(&only, &mut work) {
                // The other tools' work still shows.
                Err(FinishedPieceError::Job(PlanarJobError::Processing(
                    ProcessingError::NothingOnBed,
                ))) if runs.len() > 1 => {}
                done => done?,
            }
        } else if !run.tool.prints() {
            // A print is drawn on the face, not made in the piece.
            tool_work(run.tool, &only, &mut work)?;
        }
    }
    Ok(work)
}

/// The lines a blade cuts through the sheet, or a pen draws on it.
fn tool_work(
    tool: lasercraft_model::tool::Tool,
    document: &Document,
    work: &mut Work,
) -> Result<(), FinishedPieceError> {
    for line in (crate::foil::accessory_paths(document)?.into_iter()).flat_map(|(_, lines)| lines) {
        let starts = work.total;
        work.total += length(&line);
        if tool.is_blade() {
            work.whole.push(line.clone());
            work.cuts.push(Cut {
                points: line,
                starts,
                passes: 1.0,
            });
            continue;
        }
        let mut starts = starts;
        for edge in line.windows(2) {
            work.marks.push(Mark {
                from: edge[0],
                to: edge[1],
                width: lasercraft_model::material_context::PEN_WIDTH_MM,
                ink: 200,
                kind: MarkKind::Scored,
                starts,
            });
            starts += distance(edge[0], edge[1]);
        }
    }
    Ok(())
}

fn laser_work(document: &Document, work: &mut Work) -> Result<(), FinishedPieceError> {
    let expanded = document
        .for_output()
        .map_err(|_| PlanarJobError::Processing(ProcessingError::ClipMask))?;
    let document = &*expanded;
    let processing = crate::prepared_processing::compile_prepared_document_ordinary(
        document,
        PlanarTranslation::document_coordinates(),
    )
    .map_err(PlanarJobError::from)?;
    let mut blocks = checked_cuts(&processing)?.into_iter();
    let mut vector = |work: &mut Work, item: &crate::processing::ProcessingItem| {
        for (contour, path) in blocks.next().unwrap_or_default() {
            let passes = f64::from(item.settings.passes);
            let lines = path.burned(false);
            if item.mode == ProcessingMode::Cut {
                let mut whole = vec![path.start];
                whole.extend(path.steps.iter().map(|step| step.point));
                // A perforated outline can end with a gap, which has no step.
                let closed = item_outlines(item)
                    .iter()
                    .any(|o| o.contour == contour && crate::cut_path::closed(o.points));
                if item.settings.cut_options.perforation_enabled && closed {
                    whole.push(path.start);
                    whole.dedup();
                }
                work.whole.push(whole);
            }
            let once: f64 = lines.iter().map(|line| length(line)).sum();
            let mut at = work.total;
            for points in lines {
                let long = length(&points);
                if item.mode == ProcessingMode::Cut {
                    work.cuts.push(Cut {
                        // Done when the last pass gets there.
                        starts: at + once * (passes - 1.0),
                        points,
                        passes,
                    });
                } else {
                    let mut starts = at;
                    for edge in points.windows(2) {
                        work.marks.push(Mark {
                            from: edge[0],
                            to: edge[1],
                            width: LINE_MM,
                            // Thin, so darker than the same power on an area.
                            ink: ink(item.normalized_power_s / 10.0).saturating_add(60),
                            kind: MarkKind::Scored,
                            starts,
                        });
                        starts += distance(edge[0], edge[1]);
                    }
                }
                at += long;
            }
            work.total += once * passes;
        }
    };
    for step in job_steps(document, &processing) {
        let item = match step {
            JobStep::Item(item) => item,
            JobStep::Run(run) => {
                let plan = processing.vector_execution_plan.as_ref();
                let item = plan
                    .and_then(|plan| plan.records.get(run.record_index))
                    .and_then(|record| processing.items.get(record.source_item_index));
                match item {
                    Some(item) => item,
                    None => continue,
                }
            }
        };
        match item {
            PreparedItem::Vector(item) => vector(work, item),
            PreparedItem::Fill(fill) => {
                for pair in fill.moves.windows(2) {
                    let (from, to) = (pair[0].destination_mm, pair[1].destination_mm);
                    if pair[1].phase != FillPhase::Powered {
                        continue;
                    }
                    let power = pair[1].power_percent.unwrap_or(fill.settings.power_percent);
                    work.marks.push(Mark {
                        from,
                        to,
                        width: fill.pitch_mm,
                        ink: ink(power),
                        kind: MarkKind::Engraved,
                        starts: work.total,
                    });
                    work.total += distance(from, to);
                }
            }
            PreparedItem::Raster(raster) => raster_work(raster, work),
        }
    }
    Ok(())
}

fn raster_work(raster: &PreparedRasterItem, work: &mut Work) {
    let (mut at, mut power, before) = (None, 0_u16, work.total);
    // Each pass shows where its lines are its own.
    let scans = std::iter::once(&raster.scan).chain(&raster.turned);
    for record in scans.flat_map(|scan| scan.records()) {
        let RasterScanRecord::Move {
            destination_mm: to,
            power_s,
            phase,
            ..
        } = record
        else {
            continue;
        };
        power = power_s.unwrap_or(power);
        if let Some(from) = at
            && *phase == RasterScanPhase::GrayRun
        {
            if power > 0 {
                let share = f64::from(power) / (raster.settings.power_percent * 10.0);
                work.marks.push(Mark {
                    from,
                    to: *to,
                    width: raster.scan.pitch_mm(),
                    ink: (share * 215.0).clamp(1.0, 215.0) as u8,
                    kind: MarkKind::Image,
                    starts: work.total,
                });
            }
            work.total += distance(from, *to);
        }
        at = Some(*to);
    }
    // Otherwise the marks show on the first pass.
    let more = if raster.turned.is_empty() {
        f64::from(raster.settings.passes.max(1) - 1)
    } else {
        0.0
    };
    work.total += (work.total - before) * more;
}

type Ring = Vec<[f64; 2]>;

/// The pieces `sheet` falls into along `lines`.
fn split(sheet: &[Point], lines: &[&[Point]]) -> Vec<Vec<Ring>> {
    let sheet: Vec<Ring> = vec![sheet.iter().map(|p| [p.x, p.y]).collect()];
    let ring = |points: &[Point]| points.iter().map(|p| [p.x, p.y]).collect::<Ring>();
    let (mut closed, mut open) = (Vec::new(), Vec::new());
    for line in lines.iter().filter(|line| line.len() > 1) {
        if line.len() > 3 && line.first() == line.last() {
            closed.push(ring(&line[1..]));
        } else {
            open.push(ring(line));
        }
    }
    let mut slits = closed.stroke(StrokeStyle::new(SLIT_MM), true);
    slits.extend(open.stroke(StrokeStyle::new(SLIT_MM), false));
    if slits.is_empty() {
        return vec![sheet];
    }
    let mut pieces = sheet.overlay(&slits, OverlayRule::Difference, FillRule::NonZero);
    pieces.retain(|piece| {
        piece.first().is_some_and(|outline| {
            let outline = points(outline);
            let round = length(&outline) + distance(outline[outline.len() - 1], outline[0]);
            2.0 * area(&outline) > DUST_MM * round
        })
    });
    pieces
}

/// The opening that parts lying a slit apart leave together.
fn joined(parts: &[&[Point]]) -> Vec<Vec<Point>> {
    let rings: Vec<Vec<Ring>> = parts
        .iter()
        .map(|part| {
            let mut ring: Ring = part.iter().map(|p| [p.x, p.y]).collect();
            if signed_area(part) < 0.0 {
                ring.reverse();
            }
            vec![ring]
        })
        .collect();
    let shapes = rings.outline(&OutlineStyle::new(SLIT_MM * 0.55));
    shapes.iter().flatten().map(|ring| points(ring)).collect()
}

fn points(ring: &[[f64; 2]]) -> Vec<Point> {
    ring.iter().map(|&[x, y]| Point { x, y }).collect()
}

/// The area inside a closed outline without a repeated end point.
fn area(outline: &[Point]) -> f64 {
    signed_area(outline).abs()
}

fn signed_area(outline: &[Point]) -> f64 {
    let mut twice = 0.0;
    for (index, a) in outline.iter().enumerate() {
        let b = outline[(index + 1) % outline.len()];
        twice += a.x * b.y - b.x * a.y;
    }
    twice / 2.0
}

/// A point well inside the piece: the middle of the widest of a few rows.
fn inside(piece: &[Vec<Point>]) -> Point {
    let [_, top, _, bottom] = point_bounds(&piece[0]);
    let mut best = (0.0, piece[0][0]);
    let mut row = Vec::new();
    for step in 1..16 {
        let y = top + (bottom - top) * f64::from(step) / 16.0;
        row.clear();
        for ring in piece {
            for (index, a) in ring.iter().enumerate() {
                let b = ring[(index + 1) % ring.len()];
                if (a.y > y) != (b.y > y) {
                    row.push(a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y));
                }
            }
        }
        row.sort_unstable_by(f64::total_cmp);
        for span in row.as_chunks::<2>().0 {
            if span[1] - span[0] > best.0 {
                let x = f64::midpoint(span[0], span[1]);
                best = (span[1] - span[0], Point { x, y });
            }
        }
    }
    best.1
}

struct Hole {
    owner: usize,
    /// Its place among the openings of the owner.
    index: usize,
    bounds: [f64; 4],
    ring: Vec<Point>,
    area: f64,
}

impl Hole {
    fn contains(&self, p: Point) -> bool {
        let [left, top, right, bottom] = self.bounds;
        p.x >= left && p.x <= right && p.y >= top && p.y <= bottom && contains_point(&self.ring, p)
    }
}

fn holes(pieces: &[Vec<Vec<Point>>]) -> Vec<Hole> {
    let mut holes = Vec::new();
    for (owner, piece) in pieces.iter().enumerate() {
        for (index, ring) in piece[1..].iter().enumerate() {
            let mut closed = ring.clone();
            closed.push(ring[0]);
            holes.push(Hole {
                owner,
                index,
                bounds: point_bounds(ring),
                area: area(ring),
                ring: closed,
            });
        }
    }
    holes
}

/// How many openings `p` lies in, and the innermost.
fn nested(holes: &[Hole], p: Point) -> (usize, Option<&Hole>) {
    let mut depth = 0;
    let mut nearest: Option<&Hole> = None;
    for hole in holes.iter().filter(|hole| hole.contains(p)) {
        depth += 1;
        if nearest.is_none_or(|nearest| hole.area < nearest.area) {
            nearest = Some(hole);
        }
    }
    (depth, nearest)
}

/// The leftover sheet first, then the rest by where each lies.
fn sorted_parts(sheet: &[Point], pieces: Vec<Vec<Ring>>) -> Vec<Part> {
    let mut pieces: Vec<Vec<Vec<Point>>> = pieces
        .iter()
        .map(|piece| piece.iter().map(|ring| points(ring)).collect())
        .collect();
    let net = |piece: &Vec<Vec<Point>>| {
        area(&piece[0]) - piece[1..].iter().map(|ring| area(ring)).sum::<f64>()
    };
    // The sheet's own edge is never cut, so what touches it is left over.
    let at_edge = |piece: &Vec<Vec<Point>>| {
        piece[0].iter().any(|p| {
            sheet.iter().enumerate().any(|(index, a)| {
                let b = sheet[(index + 1) % sheet.len()];
                away(*p, *a, b) < 1e-4
            })
        })
    };
    let mut order: Vec<(bool, f64, usize)> = pieces
        .iter()
        .enumerate()
        .map(|(index, piece)| (at_edge(piece), net(piece), index))
        .collect();
    order.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    if order.first().is_none_or(|(edge, ..)| !edge) {
        // The whole sheet is cut up: nothing of it is left.
        pieces.push(vec![sheet.to_vec()]);
        order.insert(0, (true, 0.0, pieces.len() - 1));
    }
    let ordered: Vec<Vec<Vec<Point>>> = order
        .iter()
        .map(|&(_, _, index)| std::mem::take(&mut pieces[index]))
        .collect();
    let holes = holes(&ordered);
    ordered
        .into_iter()
        .zip(order)
        .enumerate()
        .map(|(index, (mut rings, (edge, area_mm2, _)))| {
            let (depth, around) = nested(&holes, inside(&rings));
            let outline = rings.remove(0);
            Part {
                kind: match depth {
                    _ if edge => PartKind::Leftover,
                    depth if depth > 0 && depth % 2 == 0 => PartKind::Offcut,
                    _ => PartKind::Part,
                },
                outline,
                openings: rings,
                inside: (index > 0).then(|| around.map_or(0, |hole| hole.owner)),
                opening: around.map(|hole| hole.index),
                freed: 0.0,
                area_mm2,
            }
        })
        .collect()
}

/// The pieces of `closed` that are still joined to something in `parts`.
fn held_parts(parts: &[Part], closed: Vec<Vec<Ring>>) -> Vec<HeldPart> {
    let closed: Vec<Vec<Vec<Point>>> = closed
        .iter()
        .map(|piece| piece.iter().map(|ring| points(ring)).collect())
        .collect();
    let mut rings: Vec<Hole> = Vec::with_capacity(parts.len());
    for (owner, part) in parts.iter().enumerate() {
        let mut ring = part.outline.clone();
        ring.push(part.outline[0]);
        rings.push(Hole {
            owner,
            index: 0,
            bounds: point_bounds(&part.outline),
            area: area(&part.outline),
            ring,
        });
    }
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); parts.len()];
    for (index, piece) in closed.iter().enumerate() {
        // The smallest outline round a point is the piece it is in.
        if let (_, Some(ring)) = nested(&rings, inside(piece)) {
            members[ring.owner].push(index);
        }
    }
    let mut held = Vec::new();
    for (owner, mut members) in members.into_iter().enumerate() {
        if members.len() < 2 {
            continue;
        }
        if parts[owner].kind == PartKind::Leftover {
            // All but the sheet itself, the one that reaches its edge.
            let widest = |&index: &usize| {
                let [left, top, right, bottom] = point_bounds(&closed[index][0]);
                (right - left) * (bottom - top)
            };
            members.sort_by(|a, b| widest(b).total_cmp(&widest(a)));
            members.remove(0);
        }
        for index in members {
            held.push(HeldPart {
                outline: closed[index][0].clone(),
                openings: closed[index][1..].to_vec(),
                held_by: owner,
            });
        }
    }
    held
}

/// How far `p` is from the line between `a` and `b`.
fn away(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let long = dx * dx + dy * dy;
    let t = if long > 0.0 {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / long).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a.x + dx * t - p.x).hypot(a.y + dy * t - p.y)
}

/// The cut edges by place, to find which of them freed a part.
struct Cuts {
    /// Both ends of each edge, and when the job is done with it.
    edges: Vec<(Point, Point, f64)>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl Cuts {
    fn new(cuts: &[Cut]) -> Self {
        let mut edges = Vec::new();
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for cut in cuts {
            let mut at = cut.starts;
            for edge in cut.points.windows(2) {
                let (a, b) = (edge[0], edge[1]);
                let long = distance(a, b);
                at += long;
                let steps = (long / CELL_MM).ceil().max(1.0) as u32;
                for step in 0..steps {
                    let point = |step: u32| {
                        let t = f64::from(step) / f64::from(steps);
                        ((a.x + (b.x - a.x) * t), (a.y + (b.y - a.y) * t))
                    };
                    let (p, q) = (point(step), point(step + 1));
                    let cell = |v: f64| (v / CELL_MM).floor() as i32;
                    for x in cell(p.0.min(q.0) - SLIT_MM)..=cell(p.0.max(q.0) + SLIT_MM) {
                        for y in cell(p.1.min(q.1) - SLIT_MM)..=cell(p.1.max(q.1) + SLIT_MM) {
                            let list = cells.entry((x, y)).or_default();
                            if list.last() != Some(&(edges.len() as u32)) {
                                list.push(edges.len() as u32);
                            }
                        }
                    }
                }
                edges.push((a, b, at));
            }
            debug_assert!(cut.passes >= 1.0);
        }
        Self { edges, cells }
    }

    /// When the last cut round `outline` is done.
    fn freed(&self, outline: &[Point]) -> f64 {
        let mut last = 0.0_f64;
        for (index, a) in outline.iter().enumerate() {
            let b = outline[(index + 1) % outline.len()];
            let middle = Point {
                x: f64::midpoint(a.x, b.x),
                y: f64::midpoint(a.y, b.y),
            };
            let cell = |v: f64| (v / CELL_MM).floor() as i32;
            let first = self
                .cells
                .get(&(cell(middle.x), cell(middle.y)))
                .into_iter()
                .flatten()
                .map(|&edge| self.edges[edge as usize])
                .filter(|&(a, b, _)| away(middle, a, b) < SLIT_MM * 0.6)
                .map(|(.., done)| done)
                .min_by(f64::total_cmp);
            last = last.max(first.unwrap_or(0.0));
        }
        last
    }
}

impl Surface {
    /// What every pass of one engraved picture leaves, at most `max_pixels`
    /// wide and high.
    pub fn of_picture(raster: &PreparedRasterItem, max_pixels: f64) -> Self {
        let mut work = Work::default();
        raster_work(raster, &mut work);
        Self::new(&work.marks, work.total, max_pixels, &AtomicBool::new(false))
    }

    fn new(marks: &[Mark], total: f64, max_pixels: f64, cancel: &AtomicBool) -> Self {
        let ends: Vec<Point> = marks.iter().flat_map(|m| [m.from, m.to]).collect();
        if ends.is_empty() {
            return Self::default();
        }
        let widest = marks.iter().fold(0.0_f64, |widest, m| widest.max(m.width));
        let [left, top, right, bottom] = point_bounds(&ends);
        let origin = [left - widest, top - widest];
        let (wide, high) = (right + widest - origin[0], bottom + widest - origin[1]);
        let pixels_per_mm = PIXELS_PER_MM.min(max_pixels / wide.max(high));
        let width = (wide * pixels_per_mm).ceil() as usize + 1;
        let height = (high * pixels_per_mm).ceil() as usize + 1;
        let mut surface = Self {
            origin,
            pixels_per_mm,
            width,
            height,
            ink: vec![0; width * height],
            when: vec![0; width * height],
            kind: vec![0; width * height],
        };
        for (index, mark) in marks.iter().enumerate() {
            if index % 4096 == 0 && cancel.load(Ordering::Relaxed) {
                break;
            }
            surface.mark(mark, total);
        }
        surface
    }

    fn mark(&mut self, mark: &Mark, total: f64) {
        let scale = self.pixels_per_mm;
        let at = |p: Point| {
            (
                (p.x - self.origin[0]) * scale,
                (p.y - self.origin[1]) * scale,
            )
        };
        let (a, b) = (at(mark.from), at(mark.to));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = dx.hypot(dy);
        if long == 0.0 {
            return;
        }
        // Never thinner than the pixels can show.
        let half = (mark.width * scale).max(1.2) / 2.0;
        let (nx, ny) = (-dy / long * half, dx / long * half);
        let corners = [
            (a.0 + nx, a.1 + ny),
            (b.0 + nx, b.1 + ny),
            (b.0 - nx, b.1 - ny),
            (a.0 - nx, a.1 - ny),
        ];
        let low = corners.iter().fold(f64::INFINITY, |low, c| low.min(c.1));
        let high = corners.iter().fold(0.0_f64, |high, c| high.max(c.1));
        let share = long / scale / total.max(f64::MIN_POSITIVE);
        let starts = mark.starts / total.max(f64::MIN_POSITIVE);
        let first = (low - 0.5).ceil().max(0.0) as usize;
        let last = ((high - 0.5).ceil().max(0.0) as usize).min(self.height);
        for row in first..last {
            let y = row as f64 + 0.5;
            let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
            for index in 0..4 {
                let (p, q) = (corners[index], corners[(index + 1) % 4]);
                if (p.1 <= y) != (q.1 <= y) {
                    let x = p.0 + (y - p.1) * (q.0 - p.0) / (q.1 - p.1);
                    left = left.min(x);
                    right = right.max(x);
                }
            }
            let begin = (left - 0.5).ceil().max(0.0) as usize;
            let end = ((right - 0.5).ceil().max(0.0) as usize).min(self.width);
            for column in begin..end {
                let index = row * self.width + column;
                // The darker mark is the one that shows.
                if self.ink[index] >= mark.ink {
                    continue;
                }
                let along = (((column as f64 + 0.5 - a.0) * dx + (y - a.1) * dy) / long / long)
                    .clamp(0.0, 1.0);
                self.ink[index] = mark.ink;
                self.kind[index] = mark.kind as u8;
                self.when[index] = ((starts + share * along) * 65535.0).ceil().max(1.0) as u16;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::CurveTransform;
    use crate::material_context::{VectorAssignment, VectorOperation};
    use crate::model::{CutOptions, Shape};

    fn rectangle(x: f64, y: f64, width: f64, height: f64) -> Shape {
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
            transform: CurveTransform {
                translate_x: x,
                translate_y: y,
                ..Default::default()
            },
        }
    }

    fn document(shapes: Vec<(Shape, VectorOperation, CutOptions)>) -> Document {
        let mut document = Document::default();
        for ((mut shape, operation, options), id) in shapes.into_iter().zip(1..) {
            shape.set_id(id);
            document.shapes.push(shape);
            let mut assignment = VectorAssignment::defaults(id);
            assignment.active_operation = operation;
            assignment.cut.settings.cut_options = options;
            document.processing_settings.push(assignment);
        }
        document
    }

    fn cut(shapes: Vec<Shape>, options: CutOptions) -> Document {
        let shapes = shapes.into_iter();
        document(shapes.map(|s| (s, VectorOperation::Cut, options)).collect())
    }

    fn piece(document: &Document) -> FinishedPiece {
        let sheet = [(0., 0.), (100., 0.), (100., 80.), (0., 80.)].map(|(x, y)| Point { x, y });
        FinishedPiece::new(document, &sheet, &AtomicBool::new(false)).unwrap()
    }

    fn kinds(piece: &FinishedPiece) -> [usize; 3] {
        [PartKind::Leftover, PartKind::Part, PartKind::Offcut].map(|kind| piece.count(kind))
    }

    #[track_caller]
    fn near(value: f64, expected: f64, tolerance: f64) {
        assert!(
            (value - expected).abs() <= tolerance,
            "{value} is not {expected}"
        );
    }

    #[test]
    fn a_closed_cut_frees_a_part_and_leaves_an_opening() {
        let piece = piece(&cut(vec![rectangle(10., 10., 40., 30.)], CutOptions::OFF));
        assert_eq!(kinds(&piece), [1, 1, 0]);
        // Half of the slit is taken from each side.
        near(piece.parts[1].area_mm2, 39.9 * 29.9, 0.01);
        near(piece.parts[0].area_mm2, 8000. - 40.1 * 30.1, 0.02);
        near(piece.parts[1].freed, 1., 1e-6);
        assert!(piece.held.is_empty() && !piece.beside_sheet);
        // The untouched sheet first, whole; then the part and its opening.
        let before = piece.at(0.);
        assert_eq!(before.len(), 1);
        assert_eq!((before[0].1.len(), &before[0].1[0]), (1, &piece.sheet));
        let after = piece.at(1.);
        assert_eq!((after.len(), after[0].1.len()), (2, 2));
    }

    #[test]
    fn cuts_that_close_nothing_free_nothing() {
        let open = line(&[(10., 10.), (60., 10.), (60., 50.), (10., 50.), (10., 12.)]);
        let piece = piece(&cut(vec![open], CutOptions::OFF));
        assert_eq!(kinds(&piece), [1, 0, 0]);
        assert_eq!(piece.at(1.).len(), 1);
        assert!(piece.surface.kind.contains(&(MarkKind::Cut as u8)));
    }

    #[test]
    fn lines_of_different_objects_can_free_a_part_together() {
        let lines = vec![
            line(&[(10., 20.), (60., 20.)]),
            line(&[(10., 50.), (60., 50.)]),
            line(&[(20., 10.), (20., 60.)]),
            line(&[(50., 10.), (50., 60.)]),
        ];
        let piece = piece(&cut(lines, CutOptions::OFF));
        assert_eq!(kinds(&piece), [1, 1, 0]);
        near(piece.parts[1].area_mm2, 29.9 * 29.9, 0.01);
        near(piece.parts[1].freed, 1., 0.1);
    }

    #[test]
    fn holes_are_offcuts_and_parts_can_lie_in_them() {
        let shapes = vec![
            circle(50., 40., 5.),
            circle(50., 40., 15.),
            rectangle(20., 10., 60., 60.),
        ];
        let piece = piece(&cut(shapes, CutOptions::OFF));
        assert_eq!(kinds(&piece), [1, 2, 1]);
        let offcut = piece
            .parts
            .iter()
            .find(|p| p.kind == PartKind::Offcut)
            .unwrap();
        near(offcut.area_mm2, std::f64::consts::PI * (225. - 25.), 7.);
        let around = &piece.parts[offcut.inside.unwrap()];
        assert_eq!((around.kind, around.inside), (PartKind::Part, Some(0)));
    }

    #[test]
    fn a_part_leaves_with_what_is_not_cut_out_of_it_yet() {
        let shapes = vec![rectangle(20., 10., 60., 60.), circle(50., 40., 10.)];
        let mut document = cut(shapes, CutOptions::OFF);
        // Its own layer, so the outside is cut before the hole.
        document.processing_settings[1].layer = 2;
        let piece = piece(&document);
        let between = 240. / (240. + std::f64::consts::TAU * 10.);
        let at = piece.at(between + 0.01);
        assert_eq!(at.len(), 2);
        assert_eq!((at[0].1.len(), at[1].1.len()), (2, 1));
        assert_eq!(piece.at(between - 0.01).len(), 1);
        assert_eq!(piece.at(1.).len(), 3);
    }

    #[test]
    fn tabs_and_perforation_hold_a_part() {
        for options in [
            CutOptions {
                tabs_enabled: true,
                ..CutOptions::OFF
            },
            CutOptions {
                perforation_enabled: true,
                ..CutOptions::OFF
            },
        ] {
            let piece = piece(&cut(vec![rectangle(10., 10., 40., 30.)], options));
            assert_eq!(kinds(&piece), [1, 0, 0], "{options:?}");
            assert_eq!(piece.held.len(), 1, "{options:?}");
            assert_eq!(piece.held[0].held_by, 0);
            near(area(&piece.held[0].outline), 39.9 * 29.9, 0.1);
        }
    }

    #[test]
    fn parts_that_share_edges_all_come_free() {
        let options = CutOptions {
            shared_edges_enabled: true,
            ..CutOptions::OFF
        };
        let shapes = (0..9)
            .map(|i| {
                rectangle(
                    10. + 20. * f64::from(i % 3),
                    10. + 20. * f64::from(i / 3),
                    20.,
                    20.,
                )
            })
            .collect();
        let piece = piece(&cut(shapes, options));
        // The middle one touches no leftover and is still a part.
        assert_eq!(kinds(&piece), [1, 9, 0]);
        assert!(piece.held.is_empty());
        for part in &piece.parts[1..] {
            near(part.area_mm2, 19.9 * 19.9, 0.1);
        }
        // They leave one opening, not nine with slivers between them.
        let sheet = &piece.at(1.)[0].1;
        assert_eq!(sheet.len(), 2);
        near(area(&sheet[1]), 60.1 * 60.1, 0.1);
        // Half way, those that are out leave no slivers either.
        let half = piece.at(0.8);
        assert!((3..10).contains(&half.len()), "{}", half.len());
        let out: f64 = half[1..]
            .iter()
            .map(|(part, _)| piece.parts[*part].area_mm2)
            .sum();
        let open: f64 = half[0].1[1..].iter().map(|ring| area(ring)).sum();
        assert!(open > out && open < out * 1.03, "{open} for {out}");
    }

    #[test]
    fn the_kerf_offset_changes_the_part() {
        let options = CutOptions {
            kerf_enabled: true,
            kerf_distance_mm: 0.5,
            ..CutOptions::OFF
        };
        let piece = piece(&cut(vec![rectangle(10., 10., 40., 30.)], options));
        near(piece.parts[1].area_mm2, 40.9 * 30.9, 0.01);
    }

    #[test]
    fn a_part_comes_free_on_its_last_pass() {
        let mut document = cut(
            vec![rectangle(10., 10., 10., 10.), rectangle(40., 10., 10., 10.)],
            CutOptions::OFF,
        );
        document.processing_settings[0].cut.settings.passes = 3;
        let piece = piece(&document);
        let mut freed: Vec<f64> = piece.parts[1..].iter().map(|p| p.freed).collect();
        freed.sort_by(f64::total_cmp);
        near(freed[0], 0.75, 0.001);
        near(freed[1], 1., 1e-6);
    }

    #[test]
    fn scores_and_engravings_mark_the_surface_only() {
        let piece = piece(&document(vec![
            (
                rectangle(10., 10., 20., 10.),
                VectorOperation::Fill,
                CutOptions::OFF,
            ),
            (
                rectangle(40., 10., 20., 10.),
                VectorOperation::Score,
                CutOptions::OFF,
            ),
        ]));
        assert_eq!(kinds(&piece), [1, 0, 0]);
        let surface = &piece.surface;
        let at = |x: f64, y: f64| {
            let column = ((x - surface.origin[0]) * surface.pixels_per_mm) as usize;
            let row = ((y - surface.origin[1]) * surface.pixels_per_mm) as usize;
            let index = row * surface.width + column;
            (surface.ink[index] > 0, surface.kind[index])
        };
        assert_eq!(at(20., 15.), (true, MarkKind::Engraved as u8));
        assert_eq!(at(50., 10.), (true, MarkKind::Scored as u8));
        assert!(!at(50., 15.).0);
    }

    #[test]
    fn work_beside_the_sheet_is_reported() {
        let across = piece(&cut(vec![rectangle(80., 10., 40., 30.)], CutOptions::OFF));
        assert!(across.beside_sheet);
        // It reaches the sheet's edge, so it is not a part of its own.
        assert_eq!(kinds(&across), [2, 0, 0]);
        assert_eq!((across.at(0.).len(), across.at(1.).len()), (1, 2));
    }

    #[test]
    fn an_empty_job_shows_the_untouched_sheet_and_a_cancelled_one_nothing() {
        let empty = piece(&Document::default());
        assert_eq!(kinds(&empty), [1, 0, 0]);
        let stopped =
            FinishedPiece::new(&Document::default(), &empty.sheet, &AtomicBool::new(true));
        assert!(matches!(stopped, Err(FinishedPieceError::Cancelled)));
    }
}
