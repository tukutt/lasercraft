//! Kerf offset, overcut and tabs for closed outlines (xTool Studio's Cut
//! options; Score has only the kerf offset), and the concentric loops of
//! Offset Fill. Perforation and shared edges apply to open outlines too;
//! otherwise those keep their planned points unchanged. Polygon offsetting is `i_overlay`'s,
//! which merges, splits and drops offset fronts where they meet.
use crate::engraving_geometry::{self, contains_point};
use crate::job::PlanarJobError;
use crate::leads::{LeadPlaces, joint};
use crate::material_context::{FillSettings, OffsetDirection};
use crate::model::{CutOptions, Point, TabPlacement};
use crate::processing::{ProcessingError, ProcessingItem};
use crate::score::PlanarTranslation;
use crate::score::quantize;
use crate::shared_edges::Shared;
use crate::vector_fill::{self, FillError, FillItem, FillMove, FillPhase};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};

/// Sharper corners than this miter ratio are bevelled, so an offset never
/// throws a corner point far from the outline.
const MITER_LIMIT: f64 = 4.0;
const EPSILON: f64 = 1e-9;

/// What the laser does along one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stretch {
    /// Cut at the item's power.
    Cut,
    /// Cut at the tab power.
    Tab,
    /// A perforation gap or an edge a neighbour cuts: the laser is off.
    Gap,
}

/// One destination and what the laser does on the way there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CutStep {
    pub point: Point,
    pub stretch: Stretch,
}

/// The start point and the moves of one pass over an outline.
#[derive(Debug)]
pub(crate) struct CutPath {
    pub start: Point,
    pub steps: Vec<CutStep>,
    /// Where `leads` may add to the path, until it has.
    pub leads: Option<LeadPlaces>,
}
impl CutPath {
    /// The lines followed with the laser on; `tabs` says whether tabs have power.
    pub fn burned(&self, tabs: bool) -> Vec<Vec<Point>> {
        let mut lines: Vec<Vec<Point>> = Vec::new();
        let (mut at, mut on) = (self.start, false);
        for step in &self.steps {
            let burns = step.stretch == Stretch::Cut || (tabs && step.stretch == Stretch::Tab);
            if burns && !on {
                lines.push(vec![at]);
            }
            if burns && let Some(line) = lines.last_mut() {
                line.push(step.point);
            }
            (at, on) = (step.point, burns);
        }
        lines
    }
}

pub(crate) fn closed(points: &[Point]) -> bool {
    points.len() >= 4 && points.first() == points.last()
}

/// Where the outline was asked to start, if it was.
fn chosen_start(item: &ProcessingItem, contour_index: Option<u32>) -> Option<Point> {
    item.start_points
        .iter()
        .find(|start| item.contours.is_none() || start.contour_index == contour_index)
        .map(|start| start.point)
}

/// A start this near a sharp corner is at the corner, where a mark shows less
/// and a lead has more room than just beside it.
const START_AT_CORNER_MM: f64 = 0.5;

/// The closed outline `points`, beginning at the point nearest `at`, or at a
/// sharp corner within `snap` of it.
fn restart(points: &[Point], at: Point, snap: f64) -> Option<Vec<Point>> {
    let lengths: Vec<f64> = points
        .windows(2)
        .map(|e| (e[1].x - e[0].x).hypot(e[1].y - e[0].y))
        .collect();
    let perimeter: f64 = lengths.iter().sum();
    let (along, point, _) = crate::hand_tabs::nearest_on(points, at)?;
    let around = |corner: f64| {
        let d = (corner - along).abs();
        d.min(perimeter - d)
    };
    let corner = sharp_corners(points, &lengths)
        .into_iter()
        .filter(|&corner| around(corner) <= snap)
        .min_by(|&a, &b| around(a).total_cmp(&around(b)));
    let along = corner.unwrap_or(along);
    // The edge that holds the start: it begins at or before it.
    let (mut edge, mut before) = (0, 0.0);
    while edge + 1 < lengths.len() && before + lengths[edge] <= along + EPSILON {
        before += lengths[edge];
        edge += 1;
    }
    let vertex = points[edge];
    let start = match corner {
        Some(_) => vertex,
        None => Point {
            x: quantize(point.x).ok()?,
            y: quantize(point.y).ok()?,
        },
    };
    let mut outline = vec![start];
    outline.extend_from_slice(&points[edge + 1..]);
    outline.extend_from_slice(&points[1..=edge]);
    outline.push(start);
    outline.dedup();
    closed(&outline).then_some(outline)
}

/// `points` from the start chosen for them; `None` to leave them as they are.
pub(crate) fn started(
    item: &ProcessingItem,
    contour_index: Option<u32>,
    points: &[Point],
) -> Option<Vec<Point>> {
    let at = chosen_start(item, contour_index).filter(|_| closed(points))?;
    restart(points, at, START_AT_CORNER_MM)
}

/// The pass of `points` that `item` cuts, with its Cut options applied.
/// Refuses a kerf offset that makes the outline vanish or split apart.
/// The `shared` stretches are left to the neighbours that cut them.
pub(crate) fn cut_path(
    item: &ProcessingItem,
    contour_index: Option<u32>,
    points: &[Point],
    shared: &[Shared],
) -> Result<CutPath, PlanarJobError> {
    let invalid = || PlanarJobError::Processing(ProcessingError::InvalidDocument);
    let start = *points.first().ok_or_else(invalid)?;
    let options = &item.settings.cut_options;
    let plain = || CutPath {
        start,
        steps: points[1..]
            .iter()
            .map(|&point| CutStep {
                point,
                stretch: Stretch::Cut,
            })
            .collect(),
        leads: None,
    };
    // Tabs placed by hand replace the automatic ones on their outline.
    let hand_tabs: Vec<Point> = item
        .hand_tabs
        .iter()
        .filter(|tab| item.contours.is_none() || tab.contour_index == contour_index)
        .map(|tab| tab.point)
        .collect();
    let without_tabs = options.tabs_skip_holes
        && hand_tabs.is_empty()
        && options.tabs_enabled
        && is_hole(item, contour_index, start);
    let options = &CutOptions {
        // Kerf offset, overcut and tabs need a closed outline.
        kerf_enabled: options.kerf_enabled && closed(points),
        overcut_enabled: options.overcut_enabled && closed(points),
        tabs_enabled: options.tabs_enabled && closed(points) && !without_tabs,
        // A perforated line stays in place; its dashes need no leads.
        leads_enabled: options.leads_enabled && closed(points) && !options.perforation_enabled,
        ..*options
    };
    if !options.needs_closed_outline()
        && !options.perforation_enabled
        && !options.leads_enabled
        && shared.is_empty()
    {
        return Ok(plain());
    }
    if !(options.kerf_enabled && options.kerf_distance_mm != 0.0) {
        return Ok(walk(points, options, &hand_tabs, shared)?.unwrap_or_else(plain));
    }
    let area = twice_area(points);
    if area == 0.0 || !area.is_finite() {
        return Err(invalid());
    }
    let outward = if is_hole(item, contour_index, start) {
        -options.kerf_distance_mm
    } else {
        options.kerf_distance_mm
    };
    // Offset the outline as a filled polygon (positive area): outward grows
    // it, inward shrinks it. One shape must remain; any holes an outward
    // offset closes off are material that is cut away anyway.
    let mut polygon = path(points);
    if area < 0.0 {
        polygon.reverse();
    }
    let too_large = || PlanarJobError::KerfTooLarge {
        object_id: item.source.id(),
    };
    let shapes = [polygon].outline(&style(outward));
    let [shape] = shapes.as_slice() else {
        return Err(too_large());
    };
    let mut outline = shape
        .first()
        .and_then(|contour| ring(contour))
        .ok_or_else(too_large)?;
    if area < 0.0 {
        outline.reverse();
    }
    // Start the cut where the outline starts.
    let nearest = (0..outline.len() - 1)
        .min_by(|&i, &j| {
            let d = |p: Point| (p.x - start.x).hypot(p.y - start.y);
            d(outline[i]).total_cmp(&d(outline[j]))
        })
        .unwrap_or(0);
    outline.pop();
    outline.rotate_left(nearest);
    outline.push(outline[0]);
    if chosen_start(item, contour_index).is_some() {
        // The corner nearest the start lies off by the offset both ways.
        let snap = START_AT_CORNER_MM + options.kerf_distance_mm.abs();
        outline = restart(&outline, start, snap).ok_or_else(too_large)?;
    }
    walk(&outline, options, &hand_tabs, &[])?.ok_or_else(too_large)
}

/// Miter joins, bevelled past `MITER_LIMIT`, offsetting by `outward` mm.
fn style(outward: f64) -> OutlineStyle<f64> {
    OutlineStyle::new(outward).line_join(LineJoin::Miter(2.0 * (1.0 / MITER_LIMIT).asin()))
}

/// A closed contour as an `i_overlay` path, without the repeated end point.
fn path(points: &[Point]) -> Vec<[f64; 2]> {
    points[..points.len() - 1]
        .iter()
        .map(|p| [p.x, p.y])
        .collect()
}

/// An `i_overlay` contour quantized and closed, clockwise on screen (a
/// positive shoelace area). `None` when quantizing leaves no area.
fn ring(contour: &[[f64; 2]]) -> Option<Vec<Point>> {
    let mut points = contour
        .iter()
        .map(|&[x, y]| {
            Some(Point {
                x: quantize(x).ok()?,
                y: quantize(y).ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    points.dedup();
    while points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    points.push(*points.first()?);
    let area = twice_area(&points);
    if points.len() < 4 || area == 0.0 {
        return None;
    }
    if area < 0.0 {
        points.reverse();
    }
    Some(points)
}

pub(crate) fn twice_area(points: &[Point]) -> f64 {
    points
        .windows(2)
        .map(|e| e[0].x * e[1].y - e[1].x * e[0].y)
        .sum()
}

/// A contour inside an odd number of the object's other closed contours is a hole.
pub(crate) fn is_hole(item: &ProcessingItem, contour_index: Option<u32>, point: Point) -> bool {
    let Some(contours) = &item.contours else {
        return false;
    };
    if let Some(hole) = contours
        .iter()
        .find(|c| Some(c.contour_index) == contour_index)
        .and_then(|c| c.source_hole)
    {
        return hole;
    }
    is_hole_among(
        contours
            .iter()
            .map(|c| (c.contour_index, c.emitted_points.as_slice())),
        contour_index,
        point,
    )
}

/// Whether `point` of contour `index` lies inside an odd number of the other
/// closed contours.
pub(crate) fn is_hole_among<'a>(
    contours: impl Iterator<Item = (u32, &'a [Point])>,
    index: Option<u32>,
    point: Point,
) -> bool {
    contours
        .filter(|&(i, points)| Some(i) != index && closed(points))
        .filter(|&(_, points)| contains_point(points, point))
        .count()
        % 2
        == 1
}

/// Offset Fill (Studio): concentric closed loops one line pitch apart. Ring
/// `k` is the whole region (holes included) offset inward by `k` pitches, so
/// fronts round holes merge and split as the material between them allows,
/// until nothing is left. Every loop runs clockwise on screen, starting at
/// its top-left vertex. Inside to Outside ends on the outline itself; Outside
/// to Inside starts on it.
pub(crate) fn offset_fill(
    shape: &crate::model::Shape,
    settings: &FillSettings,
    translation: PlanarTranslation,
) -> Result<FillItem, FillError> {
    vector_fill::check_settings(settings, translation)?;
    let region = engraving_geometry::engraving_region(
        shape,
        settings.engraving_style,
        settings.outline_width_mm,
    )?;
    let contours = engraving_geometry::region_contours(&region)?
        .into_iter()
        .map(|contour| {
            let mut points = contour
                .iter()
                .map(|p| {
                    Ok(Point {
                        x: quantize(p.x - translation.x_offset_mm)?,
                        y: quantize(p.y - translation.y_offset_mm)?,
                    })
                })
                .collect::<Result<Vec<_>, crate::score::ScoreError>>()
                .map_err(|_| FillError::Arithmetic)?;
            points.dedup();
            if !closed(&points) {
                return Err(FillError::Geometry);
            }
            Ok(points)
        })
        .collect::<Result<Vec<_>, _>>()?;
    // The region as the scan fill sees it (nonzero winding), outer contours
    // with a positive area and holes negative, as `i_overlay` offsets them.
    let source = contours
        .iter()
        .map(|c| path(c))
        .collect::<Vec<_>>()
        .simplify_shape(FillRule::NonZero);
    let pitch = 10. / f64::from(settings.density_lines_per_cm);
    let mut loops: Vec<(u32, Vec<Point>)> = Vec::new();
    let mut records = 0;
    for depth in 0u32.. {
        if records > 65_536 {
            return Err(FillError::Resource);
        }
        // Ring 0 is the region's own boundary, where overlaps have merged.
        let rings = match depth {
            0 => source.clone(),
            _ => source.outline(&style(-f64::from(depth) * pitch)),
        };
        let mut ring_loops: Vec<Vec<Point>> = rings
            .iter()
            .flatten()
            .filter_map(|contour| ring(contour))
            .collect();
        if ring_loops.is_empty() {
            break;
        }
        for points in &mut ring_loops {
            let first = (0..points.len() - 1)
                .min_by(|&i, &j| {
                    (points[i].x, points[i].y)
                        .partial_cmp(&(points[j].x, points[j].y))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap_or(0);
            points.pop();
            points.rotate_left(first);
            points.push(points[0]);
            records += points.len() + 1;
        }
        loops.extend(ring_loops.into_iter().map(|l| (depth, l)));
    }
    // Stable sorts keep contour order within one depth.
    match settings.offset_fill_direction {
        OffsetDirection::InToOut => loops.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth)),
        OffsetDirection::OutToIn => loops.sort_by_key(|&(depth, _)| depth),
    }
    let mut moves = Vec::with_capacity(records + 1);
    let mut processing_length_mm = 0.;
    for (index, (_, points)) in loops.iter().enumerate() {
        let row = index as u32;
        if index == 0 {
            moves.push(FillMove::new(points[0], FillPhase::Approach, row));
        }
        moves.push(FillMove::new(points[0], FillPhase::Travel, row));
        for edge in points.windows(2) {
            moves.push(FillMove::new(edge[1], FillPhase::Powered, row));
            processing_length_mm += (edge[1].x - edge[0].x).hypot(edge[1].y - edge[0].y);
        }
    }
    if !processing_length_mm.is_finite() {
        return Err(FillError::Arithmetic);
    }
    Ok(FillItem {
        source_id: shape.id(),
        operation: crate::material_context::VectorOperation::Fill,
        settings: settings.clone(),
        translation,
        pixel_width: 0,
        pixel_height: loops.len() as u32,
        pitch_mm: pitch,
        overscan_mm: 0.,
        moves,
        processing_length_mm,
    })
}

/// More tabs than this on one outline is refused before any are made.
const MAX_TABS: f64 = 10_000.0;

/// More perforation dashes than this on one outline is refused.
const MAX_DASHES: f64 = 1_000_000.0;

/// The dash length and period of a perforated outline, stretched so that whole
/// dashes fit: a closed outline is so many dashes and gaps, an open one starts
/// and ends with a dash.
fn dashes(length: f64, closed: bool, options: &CutOptions) -> Result<(f64, f64), PlanarJobError> {
    let (cut, skip) = (options.perforation_cut_mm, options.perforation_skip_mm);
    let last_gap = if closed { 0.0 } else { skip };
    let count = ((length + last_gap) / (cut + skip)).round().max(1.0);
    if count > MAX_DASHES {
        return Err(PlanarJobError::OutputTooLarge);
    }
    let scale = length / (count * (cut + skip) - last_gap);
    Ok((cut * scale, (cut + skip) * scale))
}

/// An outline that turns more than this within `TURN_MM` has a sharp corner.
const SHARP_TURN: f64 = 35.0 * std::f64::consts::PI / 180.0;
const TURN_MM: f64 = 0.05;
/// Automatic tabs end at least this far from a sharp corner, where they fit.
const CORNER_CLEARANCE_MM: f64 = 1.0;

/// The sharp corners of a closed outline, in mm along it.
fn sharp_corners(outline: &[Point], lengths: &[f64]) -> Vec<f64> {
    let n = lengths.len();
    let direction = |i: usize, step: usize| {
        // The far end of the edges before (`step` = n - 1) or after vertex i.
        let (mut at, mut length) = (i, 0.0);
        for _ in 0..n {
            length += if step == 1 {
                lengths[at]
            } else {
                lengths[(at + n - 1) % n]
            };
            at = (at + step) % n;
            if length >= TURN_MM {
                break;
            }
        }
        let (a, b) = if step == 1 { (i, at) } else { (at, i) };
        (outline[b].y - outline[a].y).atan2(outline[b].x - outline[a].x)
    };
    let mut corners = Vec::new();
    let mut at = 0.0;
    for (i, length) in lengths.iter().enumerate() {
        let turn = direction(i, 1) - direction(i, n - 1);
        if turn.sin().atan2(turn.cos()).abs() > SHARP_TURN {
            corners.push(at);
        }
        at += length;
    }
    corners
}

/// The centres of `count` automatic tabs. Each keeps to its own equal share of
/// the outline: in the middle, or as near it as sharp corners allow.
fn automatic_tabs(
    outline: &[Point],
    lengths: &[f64],
    count: usize,
    options: &CutOptions,
) -> Vec<f64> {
    let half = options.tab_size_mm / 2.0;
    let perimeter: f64 = lengths.iter().sum();
    let share = perimeter / count as f64;
    let mut corners = if options.tabs_avoid_corners {
        sharp_corners(outline, lengths)
    } else {
        Vec::new()
    };
    // The start is also the end.
    if corners.first() == Some(&0.0) {
        corners.push(perimeter);
    }
    let clearance = half + CORNER_CLEARANCE_MM;
    let to_corner = |s: f64| {
        let next = corners.partition_point(|&c| c < s);
        let around = |i: usize| {
            let d = (corners[i % corners.len()] - s).abs();
            d.min(perimeter - d)
        };
        around(next).min(around(next + corners.len() - 1))
    };
    (0..count)
        .map(|k| {
            let middle = (k as f64 + 0.5) * share;
            let reach = share / 2.0 - half;
            if corners.is_empty() || reach <= 0.0 || to_corner(middle) >= clearance {
                return middle;
            }
            let (low, high) = (middle - reach, middle + reach);
            // The nearest clear places lie beside a corner; when none is clear,
            // the best is between two corners or at an end of the share.
            let first = corners.partition_point(|&c| c < low - clearance);
            let last = corners.partition_point(|&c| c <= high + clearance);
            let near = &corners[first..last];
            let places = near
                .iter()
                .flat_map(|c| [c - clearance, c + clearance])
                .chain(near.windows(2).map(|pair| (pair[0] + pair[1]) / 2.0))
                .chain([low, high])
                .filter(|place| (low..=high).contains(place));
            let score = |place: f64| {
                let clear = to_corner(place).min(clearance - 1e-9);
                (clear, -(place - middle).abs())
            };
            places
                .max_by(|&a, &b| {
                    let (a, b) = (score(a), score(b));
                    a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
                })
                .unwrap_or(middle)
        })
        .collect()
}

/// The stretches `half` either side of `centres` on a closed outline, in order
/// and joined where they meet; one across the start is in two parts.
fn tab_stretches(mut centres: Vec<f64>, half: f64, perimeter: f64) -> Vec<(f64, f64)> {
    if !centres.is_empty() && 2.0 * half >= perimeter {
        return vec![(0.0, perimeter)];
    }
    centres.sort_by(f64::total_cmp);
    let mut parts: Vec<(f64, f64)> = Vec::with_capacity(centres.len() + 1);
    for centre in centres {
        let (start, end) = (centre - half, centre + half);
        parts.push((start.max(0.0), end.min(perimeter)));
        if start < 0.0 {
            parts.push((perimeter + start, perimeter));
        }
        if end > perimeter {
            parts.push((0.0, end - perimeter));
        }
    }
    parts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut joined: Vec<(f64, f64)> = Vec::with_capacity(parts.len());
    for part in parts {
        match joined.last_mut() {
            Some(last) if part.0 <= last.1 => last.1 = last.1.max(part.1),
            _ => joined.push(part),
        }
    }
    joined
}

/// Walk an outline once, a closed one then on past the start by the overcut,
/// marking the tab stretches, at the `hand_tabs` if there are any, and the
/// perforation gaps. Where a gap and a tab meet, the laser is off; the part of
/// a dash inside a tab keeps the tab power. The overcut repeats the first
/// dashes and never cuts into a gap. The `shared` stretches are left out, see
/// `leave_to_neighbours`. `None` for an outline too short to walk. Linear in
/// the edges plus the tabs, dashes and shared stretches.
fn walk(
    outline: &[Point],
    options: &CutOptions,
    hand_tabs: &[Point],
    shared: &[Shared],
) -> Result<Option<CutPath>, PlanarJobError> {
    let lengths: Vec<f64> = outline
        .windows(2)
        .map(|e| (e[1].x - e[0].x).hypot(e[1].y - e[0].y))
        .collect();
    let perimeter: f64 = lengths.iter().sum();
    if !perimeter.is_finite() || perimeter < 0.01 {
        return Ok(None);
    }
    let half = options.tab_size_mm / 2.0;
    let centres = if !options.tabs_enabled {
        Vec::new()
    } else if !hand_tabs.is_empty() {
        hand_tabs
            .iter()
            .filter_map(|&tab| Some(crate::hand_tabs::nearest_on(outline, tab)?.0))
            .collect()
    } else {
        let count = match options.tab_placement {
            TabPlacement::Count => f64::from(options.tab_count),
            TabPlacement::Spacing => (perimeter / options.tab_spacing_mm).round().max(1.0),
            TabPlacement::Placed => 0.0,
        };
        if count > MAX_TABS {
            return Err(PlanarJobError::OutputTooLarge);
        }
        automatic_tabs(outline, &lengths, count as usize, options)
    };
    let tabs = tab_stretches(centres, half, perimeter);
    let in_tab = |s: f64| {
        let s = s.rem_euclid(perimeter);
        let next = tabs.partition_point(|tab| tab.1 < s);
        tabs.get(next).is_some_and(|tab| tab.0 < s)
    };
    let perforation = options
        .perforation_enabled
        .then(|| dashes(perimeter, closed(outline), options))
        .transpose()?;
    let stretch = |s: f64| {
        let gap = perforation
            .is_some_and(|(cut, period)| s.rem_euclid(perimeter).rem_euclid(period) > cut);
        match (gap, in_tab(s)) {
            (true, _) => Stretch::Gap,
            (false, true) => Stretch::Tab,
            (false, false) => Stretch::Cut,
        }
    };
    let end = perimeter
        + if options.overcut_enabled {
            options.overcut_mm
        } else {
            0.0
        };
    let laps = (end / perimeter).ceil() as usize;
    let mut boundaries: Vec<f64> = (0..laps)
        .flat_map(|lap| {
            let base = lap as f64 * perimeter;
            tabs.iter()
                .flat_map(move |tab| [base + tab.0, base + tab.1])
        })
        .collect();
    if let Some((cut, period)) = perforation {
        for lap in 0..laps {
            let base = lap as f64 * perimeter;
            let count = (perimeter / period).ceil() as usize;
            boundaries.extend((0..count).flat_map(|k| {
                let start = base + k as f64 * period;
                [start, start + cut]
            }));
        }
    }
    for lap in 0..laps {
        let base = lap as f64 * perimeter;
        boundaries.extend(shared.iter().flat_map(|s| [base + s.start, base + s.end]));
    }
    boundaries.sort_by(f64::total_cmp);
    let shared_at = |s: f64| {
        let s = s.rem_euclid(perimeter);
        let index = shared.partition_point(|piece| piece.end < s);
        (shared.get(index)?.start < s).then_some(index)
    };
    let interpolate = |a: Point, b: Point, t: f64| -> Option<Point> {
        Some(Point {
            x: quantize(a.x + (b.x - a.x) * t).ok()?,
            y: quantize(a.y + (b.y - a.y) * t).ok()?,
        })
    };
    let mut steps: Vec<CutStep> = Vec::new();
    // The steps that skip shared stretches: step, first and last stretch.
    let mut skipped: Vec<(usize, usize, usize)> = Vec::new();
    // A gap is one move, whatever corners the outline has inside it.
    let mut push = |point, middle: f64| {
        let last = steps.len().wrapping_sub(1);
        let in_skipped = skipped.last().is_some_and(|&(step, ..)| step == last);
        if let Some(index) = shared_at(middle) {
            if in_skipped {
                steps[last].point = point;
                skipped.last_mut().expect("in a skipped stretch").2 = index;
            } else {
                skipped.push((steps.len(), index, index));
                steps.push(CutStep {
                    point,
                    stretch: Stretch::Gap,
                });
            }
            return;
        }
        let stretch = stretch(middle);
        match steps.last_mut() {
            Some(last)
                if stretch == Stretch::Gap && last.stretch == Stretch::Gap && !in_skipped =>
            {
                last.point = point
            }
            _ => steps.push(CutStep { point, stretch }),
        }
    };
    let mut at = 0.0;
    // The next boundary not yet passed: boundaries are visited once, in order.
    let mut next = 0;
    'laps: for lap in 0..laps {
        let mut edge_start = lap as f64 * perimeter;
        for (i, &length) in lengths.iter().enumerate() {
            if edge_start >= end - EPSILON {
                break 'laps;
            }
            let (a, b) = (outline[i], outline[i + 1]);
            let edge_end = edge_start + length;
            let stop = edge_end.min(end);
            while let Some(&x) = boundaries.get(next).filter(|&&x| x < stop - EPSILON) {
                next += 1;
                if x <= at + EPSILON {
                    continue;
                }
                let Some(point) = interpolate(a, b, (x - edge_start) / length) else {
                    return Ok(None);
                };
                push(point, (at + x) / 2.0);
                at = x;
            }
            let point = if stop < edge_end {
                let Some(point) = interpolate(a, b, (stop - edge_start) / length) else {
                    return Ok(None);
                };
                point
            } else {
                b
            };
            if stop > at + EPSILON {
                push(point, (at + stop) / 2.0);
                at = stop;
            }
            edge_start = edge_end;
        }
    }
    let leads = options.leads_enabled.then(|| {
        // Leads join a plain cut: not a tab, which holds the part there, nor
        // an edge shared with a neighbour, where there is no waste.
        let probe = 1e-6;
        let whole = shared_at(probe).is_none() && shared_at(perimeter - probe).is_none();
        let plain = |s: f64| whole && stretch(s) == Stretch::Cut && shared_at(s).is_none();
        let place = |wanted: f64, probe: f64, at: f64| {
            (wanted > 0.0 && plain(probe))
                .then(|| joint(outline, &lengths, at))
                .flatten()
        };
        LeadPlaces {
            outline: outline.to_vec(),
            lead_in: place(options.lead_in_mm, probe, 0.0),
            lead_out: place(options.lead_out_mm, end - probe, end),
        }
    });
    let mut path = CutPath {
        start: outline[0],
        steps,
        leads,
    };
    if !skipped.is_empty() {
        let joins: Option<Vec<_>> = skipped
            .iter()
            .map(|&(step, first, last)| {
                let near = |p: Point| {
                    Some(Point {
                        x: quantize(p.x).ok()?,
                        y: quantize(p.y).ok()?,
                    })
                };
                Some((step, near(shared[first].from)?, near(shared[last].to)?))
            })
            .collect();
        let Some(joins) = joins else {
            return Ok(None);
        };
        path = leave_to_neighbours(path, &joins, closed(outline));
    }
    while path
        .steps
        .last()
        .is_some_and(|step| step.stretch == Stretch::Gap)
    {
        path.steps.pop();
    }
    Ok(Some(path))
}

/// Finish a path that skips shared stretches. Each join is the skipping step
/// and the neighbour's points where it leaves and comes back: the cut goes on
/// to the neighbour's line and starts again from it, so edges a little apart
/// leave no uncut bridge. Leading gaps move the start instead.
fn leave_to_neighbours(path: CutPath, skips: &[(usize, Point, Point)], closed: bool) -> CutPath {
    let leads = path.leads;
    let mut start = path.start;
    let mut steps: Vec<CutStep> = Vec::with_capacity(path.steps.len() + 2 * skips.len());
    let mut joins = skips.iter().peekable();
    for (index, &step) in path.steps.iter().enumerate() {
        let gap = |steps: &mut Vec<CutStep>, start: &mut Point, point| match steps.last_mut() {
            None => *start = point,
            Some(last) if last.stretch == Stretch::Gap => last.point = point,
            Some(_) => steps.push(CutStep {
                point,
                stretch: Stretch::Gap,
            }),
        };
        let Some(&(_, leaves, returns)) = joins.next_if(|&&(at, ..)| at == index) else {
            match step.stretch {
                Stretch::Gap => gap(&mut steps, &mut start, step.point),
                _ => steps.push(step),
            }
            continue;
        };
        if let Some(&last) = steps.last()
            && last.stretch != Stretch::Gap
            && last.point != leaves
        {
            steps.push(CutStep {
                point: leaves,
                ..last
            });
        }
        let next = path.steps.get(index + 1).map(|next| next.stretch);
        match next {
            Some(stretch) if stretch != Stretch::Gap && returns != step.point => {
                gap(&mut steps, &mut start, returns);
                steps.push(CutStep {
                    point: step.point,
                    stretch,
                });
            }
            _ => gap(&mut steps, &mut start, step.point),
        }
    }
    // A closed outline without overcut ends where it starts: a stretch skipped
    // on one side of that point is joined from the other.
    if let (true, [first, ..], [.., last], [first_skip, ..], [.., last_skip]) = (
        closed,
        path.steps.as_slice(),
        path.steps.as_slice(),
        skips,
        skips,
    ) && last.point == path.start
    {
        if first_skip.0 == 0 && last.stretch != Stretch::Gap && first_skip.1 != last.point {
            steps.push(CutStep {
                point: first_skip.1,
                ..*last
            });
        }
        if last_skip.0 == path.steps.len() - 1
            && first.stretch != Stretch::Gap
            && last_skip.2 != path.start
        {
            start = last_skip.2;
            steps.insert(
                0,
                CutStep {
                    point: path.start,
                    ..*first
                },
            );
        }
    }
    CutPath {
        start,
        steps,
        leads,
    }
}

#[cfg(test)]
mod tests {
    use super::Stretch;
    use crate::compound::{CompoundOutline, OutlineContour};
    use crate::curves::CurveSegment;
    use crate::job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job,
        prepare_planar_job,
    };
    use crate::material_context::{FillSettings, FillType, OffsetDirection, VectorOperation};
    use crate::model::{
        CutOptions, Document, Point, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape,
        TabPlacement,
    };
    use crate::score::PlanarTranslation;

    #[test]
    fn closely_spaced_tabs_on_a_dense_outline_walk_in_linear_time() {
        // 32,768 vertices on a 100 mm circle with a tab every millimetre.
        let n = 32_768;
        let outline: Vec<Point> = (0..=n)
            .map(|k| {
                let angle = (k % n) as f64 * std::f64::consts::TAU / n as f64;
                Point {
                    x: 150.0 + 100.0 * angle.cos(),
                    y: 150.0 + 100.0 * angle.sin(),
                }
            })
            .collect();
        let options = CutOptions {
            tabs_enabled: true,
            tab_placement: TabPlacement::Spacing,
            tab_spacing_mm: 1.0,
            ..CutOptions::OFF
        };
        let started = std::time::Instant::now();
        let path = super::walk(&outline, &options, &[], &[]).unwrap().unwrap();
        assert!(
            started.elapsed().as_secs_f64() < 1.0,
            "{:?}",
            started.elapsed()
        );
        let tabs = path
            .steps
            .windows(2)
            .filter(|pair| pair[1].stretch == Stretch::Tab && pair[0].stretch == Stretch::Cut)
            .count();
        assert!((627..=629).contains(&tabs), "{tabs}");
        // Over 10,000 tabs on one outline is refused before any are made.
        let huge: Vec<Point> = [(0., 0.), (3000., 0.), (3000., 3000.), (0., 3000.), (0., 0.)]
            .map(|(x, y)| Point { x, y })
            .to_vec();
        assert!(matches!(
            super::walk(&huge, &options, &[], &[]),
            Err(crate::job::PlanarJobError::OutputTooLarge)
        ));
    }

    #[test]
    fn hand_only_tabs_leave_other_outlines_without_any() {
        let square: Vec<Point> = [(0., 0.), (30., 0.), (30., 30.), (0., 30.), (0., 0.)]
            .map(|(x, y)| Point { x, y })
            .to_vec();
        let options = CutOptions {
            tabs_enabled: true,
            tab_placement: TabPlacement::Placed,
            ..CutOptions::OFF
        };
        let tabs = |placed: &[Point]| {
            let path = super::walk(&square, &options, placed, &[]).unwrap();
            path.map_or(0, |path| {
                (path.steps.iter())
                    .filter(|step| step.stretch == Stretch::Tab)
                    .count()
            })
        };
        assert_eq!(tabs(&[]), 0);
        assert!(tabs(&[Point { x: 30., y: 12. }]) > 0);
    }

    fn job(shape: Shape, cut_options: CutOptions) -> String {
        let (document, context) = prepare(shape, cut_options);
        motion(&document, context)
    }

    /// The motion of every element of the job for `document`.
    fn motion(document: &Document, context: PlanarJobContext) -> String {
        let ordinary = prepare_ordinary_planar_job(document, context).unwrap();
        if !matches!(
            document.shapes[0],
            Shape::Outline { .. } | Shape::Ellipse { .. }
        ) {
            // A compound outline is one element in the diagnostic route, and
            // a curve starts elsewhere.
            let diagnostic = prepare_planar_job(document, context).unwrap();
            assert_eq!(ordinary.gcode, diagnostic.gcode);
        }
        let lines = ordinary.gcode.lines().count();
        assert_eq!(
            ordinary.motion_line_metadata.last().unwrap().line_number as usize,
            lines
                - ordinary
                    .gcode
                    .lines()
                    .rev()
                    .position(|l| l == "# motion_end")
                    .unwrap()
                - 1
        );
        ordinary
            .gcode
            .split("\"useOffset\":true}\n")
            .skip(1)
            .map(|element| element.split("# motion_end").next().unwrap())
            .collect()
    }

    fn prepare(shape: Shape, cut_options: CutOptions) -> (Document, PlanarJobContext) {
        let document = Document {
            processing_settings: vec![
                ProcessingAssignment {
                    shape_id: shape.id(),
                    active_mode: ProcessingMode::Cut,
                    score: None,
                    cut: Some(ProcessSettings {
                        power_percent: 1.0,
                        speed_mm_s: 16.0,
                        passes: 1,
                        cut_options,
                    }),
                }
                .into(),
            ],
            shapes: vec![shape],
            ..Document::default()
        }
        .with_vector_bindings();
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(3.0),
        };
        (document, context)
    }

    /// The 50.831 mm square of the Studio cut samples
    /// (lasercraft-research:notes/docs/research/studio-ui/cut-fill-bitmap-2026-12.md §1).
    fn square() -> Shape {
        Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 34.926,
            y: 47.659,
            width: 50.831,
            height: 50.832,
        }
    }

    fn kerf(distance: f64) -> CutOptions {
        CutOptions {
            kerf_enabled: true,
            kerf_distance_mm: distance,
            ..CutOptions::OFF
        }
    }

    #[test]
    fn plain_cut_matches_studio() {
        assert_eq!(
            job(square(), CutOptions::OFF),
            "G0X34.926Y47.659\nG0Z3.000\nG0X34.926Y47.659\nG1X85.757Y47.659S10F960\nG1X85.757Y98.491\nG1X34.926Y98.491\nG1X34.926Y47.659\n"
        );
        // Disabled options keep their values and change nothing.
        let disabled = CutOptions {
            kerf_distance_mm: 0.4,
            overcut_mm: 1.0,
            tab_count: 5,
            ..CutOptions::OFF
        };
        assert_eq!(job(square(), disabled), job(square(), CutOptions::OFF));
    }

    #[test]
    fn kerf_moves_an_outer_outline_outward_for_positive_values() {
        assert_eq!(
            job(square(), kerf(0.2)),
            "G0X34.726Y47.459\nG0Z3.000\nG0X34.726Y47.459\nG1X85.957Y47.459S10F960\nG1X85.957Y98.691\nG1X34.726Y98.691\nG1X34.726Y47.459\n"
        );
        assert_eq!(
            job(square(), kerf(-0.2)),
            "G0X35.126Y47.859\nG0Z3.000\nG0X35.126Y47.859\nG1X85.557Y47.859S10F960\nG1X85.557Y98.291\nG1X35.126Y98.291\nG1X35.126Y47.859\n"
        );
    }

    fn rectangle(width: f64, height: f64) -> Shape {
        Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 10.0,
            y: 10.0,
            width,
            height,
        }
    }

    #[test]
    fn focus_offset_adds_to_the_distance_and_stays_in_range() {
        let focus = |focus_offset_mm| CutOptions {
            focus_offset_mm,
            ..CutOptions::OFF
        };
        // Studio's single-step focus descent: Distance 3 + 3 gives Z 6.
        assert!(job(square(), focus(3.0)).contains("\nG0Z6.000\n"));
        assert!(job(square(), focus(-3.0)).contains("\nG0Z0.000\n"));
        let refused = crate::job::PlanarJobError::FocusOutOfRange { object_id: 1 };
        let (document, mut context) = prepare(square(), focus(-3.5));
        assert_eq!(
            prepare_ordinary_planar_job(&document, context).unwrap_err(),
            refused
        );
        context.manual_distance_mm = Some(25.0);
        let (document, _) = prepare(square(), focus(8.5));
        assert_eq!(
            prepare_ordinary_planar_job(&document, context).unwrap_err(),
            refused
        );
        assert!(refused.to_string().contains("0 to 33 mm"));
        // Stepwise descent: every pass's Z must be in range, the last included.
        let (mut document, context) = prepare(
            square(),
            CutOptions {
                focus_step_mm: 12.0,
                ..focus(1.0)
            },
        );
        document.processing_settings[0].cut.settings.passes = 4;
        assert_eq!(
            prepare_ordinary_planar_job(&document, context).unwrap_err(),
            refused
        );
        document.processing_settings[0].cut.settings.passes = 2;
        let gcode = prepare_ordinary_planar_job(&document, context)
            .unwrap()
            .gcode;
        assert!(gcode.contains("\nG0Z4.000\n") && gcode.contains("\nG0Z16.000\n"));
        let mut context = context;
        // An offset needs a Distance to add to.
        context.manual_distance_mm = None;
        assert_eq!(
            prepare_planar_job(&document, context).unwrap_err(),
            crate::job::PlanarJobError::InvalidContext
        );
    }

    #[test]
    fn kerf_that_collapses_or_inverts_a_contour_is_refused() {
        let refused = crate::job::PlanarJobError::KerfTooLarge { object_id: 1 };
        for (shape, distance) in [
            (rectangle(1.0, 1.0), -0.5),
            (rectangle(1.0, 1.0), -0.6),
            (rectangle(0.3, 10.0), -0.2),
        ] {
            let (document, context) = prepare(shape, kerf(distance));
            let error = prepare_ordinary_planar_job(&document, context).unwrap_err();
            assert_eq!(error, refused, "{distance}");
            assert!(
                error
                    .to_string()
                    .starts_with("Kerf offset is too large for this shape (object #1)")
            );
            assert_eq!(prepare_planar_job(&document, context).unwrap_err(), refused);
        }
        assert_eq!(
            job(rectangle(10.0, 10.0), kerf(-0.2)),
            "G0X10.2Y10.2\nG0Z3.000\nG0X10.2Y10.2\nG1X19.8Y10.2S10F960\nG1X19.8Y19.8\nG1X10.2Y19.8\nG1X10.2Y10.2\n"
        );
        // Outward kerf never collapses an outer outline.
        job(rectangle(0.3, 10.0), kerf(0.2));
    }

    /// An acute corner's outward kerf is bevelled, not refused, even though
    /// the bevel passes nearer the tip than the kerf distance.
    #[test]
    fn kerf_bevels_an_acute_corner() {
        let p = |x, y| Point { x, y };
        let shape = Shape::Path {
            id: 1,
            points: vec![p(50., 50.), p(70., 51.), p(50., 52.), p(50., 50.)],
            transform: Default::default(),
        };
        let motion = job(shape, kerf(0.1));
        let points: Vec<Point> = motion
            .lines()
            .skip(2)
            .filter_map(|l| {
                let (x, rest) = l.split_once('X')?.1.split_once('Y')?;
                let y = rest.split('S').next()?;
                Some(p(x.parse().ok()?, y.parse().ok()?))
            })
            .collect();
        // Starts beside the outline's start; the tip is cut off within the
        // miter limit (4 x 0.1 mm) instead of spiking 4 mm out, and every
        // corner keeps the kerf distance from the outline.
        assert_eq!(points[0], p(50.005, 49.9), "{motion}");
        let tip = points.iter().map(|q| q.x).fold(f64::MIN, f64::max);
        assert!(tip > 70.3 && tip <= 70.4, "{motion}");
        let outline = [p(50., 50.), p(70., 51.), p(50., 52.), p(50., 50.)];
        for q in &points {
            let gap = outline
                .windows(2)
                .map(|e| crate::engraving_geometry::segment_distance(*q, e[0], e[1]))
                .fold(f64::MAX, f64::min);
            assert!(gap > 0.099, "{q:?} {gap}: {motion}");
        }
        assert_eq!(points.first(), points.last(), "{motion}");
    }

    #[test]
    fn overcut_runs_on_along_the_first_side() {
        let options = CutOptions {
            overcut_enabled: true,
            overcut_mm: 1.0,
            ..CutOptions::OFF
        };
        assert_eq!(
            job(square(), options),
            "G0X34.926Y47.659\nG0Z3.000\nG0X34.926Y47.659\nG1X85.757Y47.659S10F960\nG1X85.757Y98.491\nG1X34.926Y98.491\nG1X34.926Y47.659\nG1X35.926Y47.659\n"
        );
    }

    #[test]
    fn tabs_are_zero_power_stretches_between_break_point_markers() {
        // Studio's sample: 2 tabs of 0.5 mm at 0 %, kerf +0.2 and overcut 0.5.
        // The tabs are centred a quarter and three quarters round the loop,
        // at the far corners from the start.
        let options = CutOptions {
            overcut_enabled: true,
            tabs_enabled: true,
            tabs_avoid_corners: false,
            ..kerf(0.2)
        };
        assert_eq!(
            job(square(), options),
            "G0X34.726Y47.459\nG0Z3.000\nG0X34.726Y47.459\n\
             G1X85.707Y47.459S10F960\n\
             # breakPointStart\nG0X85.707Y47.459\nG1X85.957Y47.459S0F960\nG1X85.957Y47.71\n# breakPointEnd\n\
             G0X85.957Y47.71\nG1X85.957Y98.691S10F960\n\
             G1X34.975Y98.691\n\
             # breakPointStart\nG0X34.975Y98.691\nG1X34.726Y98.691S0F960\nG1X34.726Y98.44\n# breakPointEnd\n\
             G0X34.726Y98.44\nG1X34.726Y47.459S10F960\n\
             G1X35.226Y47.459\n"
        );
        // By spacing: about one tab per 100 mm of a 204.9 mm loop gives two.
        let spaced = CutOptions {
            tab_placement: TabPlacement::Spacing,
            tab_count: 7,
            ..options
        };
        assert_eq!(job(square(), spaced), job(square(), options));
    }

    #[test]
    fn kerf_moves_holes_the_other_way_and_leaves_open_paths() {
        let contour = |x0: f64, x1: f64| OutlineContour {
            start: Point { x: x0, y: x0 },
            segments: [(x1, x0), (x1, x1), (x0, x1), (x0, x0)]
                .map(|(x, y)| CurveSegment::Line { to: Point { x, y } })
                .to_vec(),
            closed: true,
        };
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline {
                contours: vec![contour(10.0, 30.0), contour(15.0, 25.0)],
            },
            transform: Default::default(),
        };
        let motion = job(shape, kerf(0.5));
        let xs: Vec<f64> = motion
            .lines()
            .filter_map(|l| l.split_once('X')?.1.split_once('Y')?.0.parse().ok())
            .collect();
        for expected in [9.5, 30.5, 15.5, 24.5] {
            assert!(xs.contains(&expected), "{expected}: {motion}");
        }
        for unexpected in [10.0, 30.0, 15.0, 25.0, 14.5, 25.5] {
            assert!(!xs.contains(&unexpected), "{unexpected}: {motion}");
        }
        let open = Shape::Path {
            id: 1,
            points: vec![Point { x: 10.0, y: 10.0 }, Point { x: 30.0, y: 12.0 }],
            transform: Default::default(),
        };
        let options = CutOptions {
            overcut_enabled: true,
            tabs_enabled: true,
            ..kerf(0.5)
        };
        assert_eq!(job(open.clone(), options), job(open, CutOptions::OFF));
    }

    fn tabs(count: u8, size: f64) -> CutOptions {
        CutOptions {
            tabs_enabled: true,
            tab_count: count,
            tab_size_mm: size,
            ..CutOptions::OFF
        }
    }

    /// The middle of each tab in a motion, in the order cut.
    fn tab_centres(motion: &str) -> Vec<(f64, f64)> {
        let point = |line: &str| -> (f64, f64) {
            let end = line.find('S').unwrap_or(line.len());
            let (x, y) = line[3..end].split_once('Y').unwrap();
            (x.parse().unwrap(), y.parse().unwrap())
        };
        motion
            .split("# breakPointStart\n")
            .skip(1)
            .map(|tab| {
                let tab = tab.split("# breakPointEnd").next().unwrap();
                let ends: Vec<_> = tab.lines().map(point).collect();
                let (a, b) = (ends[0], ends[ends.len() - 1]);
                ((a.0 + b.0) / 2., (a.1 + b.1) / 2.)
            })
            .collect()
    }

    #[test]
    fn automatic_tabs_keep_off_sharp_corners() {
        // Evenly spread, two tabs of a square fall on two of its corners: each
        // starts 1 mm past its corner instead.
        assert_eq!(
            job(box_at(10.0, 10.0, 20.0, 20.0), tabs(2, 2.0)),
            "G0X10Y10\nG0Z3.000\nG0X10Y10\nG1X30Y10S10F960\nG1X30Y11\n\
             # breakPointStart\nG0X30Y11\nG1X30Y13S0F960\n# breakPointEnd\n\
             G0X30Y13\nG1X30Y30S10F960\nG1X10Y30\nG1X10Y29\n\
             # breakPointStart\nG0X10Y29\nG1X10Y27S0F960\n# breakPointEnd\n\
             G0X10Y27\nG1X10Y10S10F960\n"
        );
        let on_corners = CutOptions {
            tabs_avoid_corners: false,
            ..tabs(2, 2.0)
        };
        assert!(
            job(box_at(10.0, 10.0, 20.0, 20.0), on_corners)
                .contains("G0X29Y10\nG1X30Y10S0F960\nG1X30Y11\n# breakPointEnd\n")
        );
        // Four fall mid-side already and stay there.
        assert_eq!(
            tab_centres(&job(box_at(10.0, 10.0, 20.0, 20.0), tabs(4, 2.0))),
            [(20.0, 10.0), (30.0, 20.0), (20.0, 30.0), (10.0, 20.0)]
        );
        // Sides too short to clear both corners: the middle of a side.
        assert_eq!(
            tab_centres(&job(box_at(10.0, 10.0, 2.0, 2.0), tabs(2, 0.5))),
            [(12.0, 11.0), (10.0, 11.0)]
        );
        // Many tabs keep their number and never meet.
        let many = job(box_at(10.0, 10.0, 12.0, 8.0), tabs(9, 1.0));
        assert_eq!(tab_centres(&many).len(), 9);
        // A circle has no corner: the tabs stay evenly spread.
        let circle = Shape::Ellipse {
            id: 1,
            radius_x: 20.0,
            radius_y: 20.0,
            transform: crate::curves::CurveTransform {
                translate_x: 50.0,
                translate_y: 50.0,
                ..Default::default()
            },
        };
        let centres = tab_centres(&job(circle, tabs(2, 0.5)));
        assert_eq!(centres.len(), 2);
        let across = (centres[0].0 - centres[1].0).hypot(centres[0].1 - centres[1].1);
        assert!((across - 40.0).abs() < 0.02, "{centres:?}");
    }

    /// A 20 mm square with a 10 mm hole, and tabs placed on the canvas.
    fn washer(options: CutOptions, placed: &[(f64, f64)]) -> String {
        let contour = |x0: f64, x1: f64| OutlineContour {
            start: Point { x: x0, y: x0 },
            segments: [(x1, x0), (x1, x1), (x0, x1), (x0, x0)]
                .map(|(x, y)| CurveSegment::Line { to: Point { x, y } })
                .to_vec(),
            closed: true,
        };
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline {
                contours: vec![contour(10.0, 30.0), contour(15.0, 25.0)],
            },
            transform: Default::default(),
        };
        let points: Vec<_> = placed.iter().map(|&(x, y)| Point { x, y }).collect();
        let anchors = crate::hand_tabs::place(&shape, &points).unwrap();
        let (mut document, context) = prepare(shape, options);
        document.processing_settings[0].hand_tabs = anchors;
        motion(&document, context)
    }

    #[test]
    fn placed_tabs_replace_the_automatic_ones_on_their_outline_only() {
        let sorted = |motion: &str| {
            let mut centres = tab_centres(motion);
            centres.sort_by(|a, b| a.partial_cmp(b).unwrap());
            centres
        };
        // Automatic: one on each outline, a half turn from the start.
        let automatic = sorted(&washer(tabs(1, 2.0), &[]));
        assert_eq!(automatic, [(23.0, 25.0), (28.0, 30.0)]);
        // Two on the outside; the hole keeps its automatic tab.
        assert_eq!(
            sorted(&washer(tabs(1, 2.0), &[(20.0, 10.0), (30.0, 12.5)])),
            [(20.0, 10.0), (23.0, 25.0), (30.0, 12.5)]
        );
        // One on the hole only.
        assert_eq!(
            sorted(&washer(tabs(1, 2.0), &[(15.0, 18.0)])),
            [(15.0, 18.0), (28.0, 30.0)]
        );
        // Holes without automatic tabs; one placed there by hand stays.
        let skip = CutOptions {
            tabs_skip_holes: true,
            ..tabs(1, 2.0)
        };
        assert_eq!(sorted(&washer(skip, &[])), [(28.0, 30.0)]);
        assert_eq!(
            sorted(&washer(skip, &[(15.0, 18.0)])),
            [(15.0, 18.0), (28.0, 30.0)]
        );
        // With tabs off, placed tabs do nothing.
        assert_eq!(
            washer(CutOptions::OFF, &[(20.0, 10.0)]),
            washer(CutOptions::OFF, &[])
        );
    }

    /// Placed at the start of the outline, a tab covers both sides of it; the
    /// kerf offset moves the tab with the cut.
    #[test]
    fn a_placed_tab_may_sit_on_the_start_and_moves_with_the_kerf() {
        let place = |options: CutOptions, at: &[(f64, f64)]| {
            let (mut document, context) = prepare(box_at(10.0, 10.0, 20.0, 20.0), options);
            let points: Vec<_> = at.iter().map(|&(x, y)| Point { x, y }).collect();
            document.processing_settings[0].hand_tabs =
                crate::hand_tabs::place(&document.shapes[0], &points).unwrap();
            motion(&document, context)
        };
        assert_eq!(
            place(tabs(2, 2.0), &[(10.0, 10.0)]),
            "G0X10Y10\nG0Z3.000\nG0X10Y10\n\
             # breakPointStart\nG0X10Y10\nG1X11Y10S0F960\n# breakPointEnd\n\
             G0X11Y10\nG1X30Y10S10F960\nG1X30Y30\nG1X10Y30\nG1X10Y11\n\
             # breakPointStart\nG0X10Y11\nG1X10Y10S0F960\n# breakPointEnd\n"
        );
        let options = CutOptions {
            kerf_enabled: true,
            kerf_distance_mm: 0.5,
            ..tabs(2, 2.0)
        };
        assert_eq!(
            tab_centres(&place(options, &[(20.0, 10.0), (30.0, 15.0)])),
            [(20.0, 9.5), (30.5, 15.0)]
        );
        // Overlapping tabs are one.
        assert_eq!(
            tab_centres(&place(tabs(2, 2.0), &[(20.0, 10.0), (21.0, 10.0)])),
            [(20.5, 10.0)]
        );
    }

    fn perforated(cut: f64, skip: f64) -> CutOptions {
        CutOptions {
            perforation_enabled: true,
            perforation_cut_mm: cut,
            perforation_skip_mm: skip,
            ..CutOptions::OFF
        }
    }

    fn box_at(x: f64, y: f64, width: f64, height: f64) -> Shape {
        Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 1,
            x,
            y,
            width,
            height,
        }
    }

    fn line(length: f64) -> Shape {
        Shape::Path {
            id: 1,
            points: vec![
                Point { x: 10.0, y: 10.0 },
                Point {
                    x: 10.0 + length,
                    y: 10.0,
                },
            ],
            transform: Default::default(),
        }
    }

    /// Every gap is a rapid move, so the laser is off in it, and each dash
    /// states its power again. A gap that holds a corner goes straight across.
    #[test]
    fn perforation_leaves_gaps_with_the_laser_off_round_a_square() {
        // 40 mm round: eight dashes of 3 mm and gaps of 2 mm. The last gap
        // ends at the start and needs no move.
        assert_eq!(
            job(box_at(10.0, 10.0, 12.0, 8.0), perforated(3.0, 2.0)),
            "G0X10Y10\nG0Z3.000\nG0X10Y10\nG1X13Y10S10F960\n\
             G0X15Y10\nG1X18Y10S10F960\n\
             G0X20Y10\nG1X22Y10S10F960\nG1X22Y11\n\
             G0X22Y13\nG1X22Y16S10F960\n\
             G0X22Y18\nG1X19Y18S10F960\n\
             G0X17Y18\nG1X14Y18S10F960\n\
             G0X12Y18\nG1X10Y18S10F960\nG1X10Y17\n\
             G0X10Y15\nG1X10Y12S10F960\n"
        );
        // 40 mm round in tens: the second gap turns the corner at 22,18.
        let motion = job(box_at(10.0, 10.0, 12.0, 8.0), perforated(6.0, 4.0));
        assert!(
            motion.contains("G1X22Y10S10F960\nG1X22Y14\nG0X22Y18\nG1X16Y18S10F960\n"),
            "{motion}"
        );
        let motion = job(box_at(10.0, 10.0, 12.0, 8.0), perforated(4.0, 9.0));
        // Three periods of 13.333 mm; the first gap runs from 4.103 past the
        // corner at 12 to 13.333.
        assert!(
            motion.contains("G1X14.103Y10S10F960\nG0X22Y11.333\nG1X22Y15.436S10F960\n"),
            "{motion}"
        );
    }

    #[test]
    fn perforation_starts_and_ends_an_open_line_with_a_dash() {
        assert_eq!(
            job(line(13.0), perforated(3.0, 2.0)),
            "G0X10Y10\nG0Z3.000\nG0X10Y10\nG1X13Y10S10F960\nG0X15Y10\nG1X18Y10S10F960\nG0X20Y10\nG1X23Y10S10F960\n"
        );
        // A tenth longer: three dashes still, every length a tenth longer.
        assert_eq!(
            job(line(14.3), perforated(3.0, 2.0)),
            "G0X10Y10\nG0Z3.000\nG0X10Y10\nG1X13.3Y10S10F960\nG0X15.5Y10\nG1X18.8Y10S10F960\nG0X21Y10\nG1X24.3Y10S10F960\n"
        );
        // A line too short for a gap is one dash.
        assert_eq!(
            job(line(3.0), perforated(3.0, 2.0)),
            job(line(3.0), CutOptions::OFF)
        );
        // A closed outline always keeps a gap, so nothing falls out.
        assert!(
            job(box_at(10.0, 10.0, 0.5, 0.5), perforated(3.0, 2.0))
                .ends_with("G1X10.5Y10S10F960\nG1X10.5Y10.5\nG1X10.3Y10.5\n")
        );
        // Kerf offset, overcut and tabs still leave an open line alone.
        let options = CutOptions {
            overcut_enabled: true,
            tabs_enabled: true,
            kerf_enabled: true,
            kerf_distance_mm: 0.5,
            ..perforated(3.0, 2.0)
        };
        assert_eq!(
            job(line(13.0), options),
            job(line(13.0), perforated(3.0, 2.0))
        );
    }

    #[test]
    fn a_perforation_gap_wins_over_a_tab_and_the_overcut_repeats_the_first_dash() {
        // 40 mm in dashes of 6 and gaps of 4; one 4 mm tab at 18..22 round the
        // outline, 5 % power. The gap at 16..20 stays off, the tab keeps the
        // start of the dash at 20..22.
        let options = CutOptions {
            tabs_enabled: true,
            tab_count: 1,
            tab_size_mm: 4.0,
            tab_power_percent: 5.0,
            tabs_avoid_corners: false,
            overcut_enabled: true,
            overcut_mm: 1.0,
            ..perforated(6.0, 4.0)
        };
        assert_eq!(
            job(box_at(10.0, 10.0, 12.0, 8.0), options),
            "G0X10Y10\nG0Z3.000\nG0X10Y10\nG1X16Y10S10F960\n\
             G0X20Y10\nG1X22Y10S10F960\nG1X22Y14\n\
             G0X22Y18\n# breakPointStart\nG0X22Y18\nG1X20Y18S50F960\n# breakPointEnd\n\
             G0X20Y18\nG1X16Y18S10F960\n\
             G0X12Y18\nG1X10Y18S10F960\nG1X10Y14\n\
             G0X10Y10\nG1X11Y10S10F960\n"
        );
    }

    /// On a circle every dash follows the curve and has the asked length, and
    /// the dashes add up to their share of the outline.
    #[test]
    fn perforation_follows_a_curved_outline() {
        let circle = Shape::Ellipse {
            id: 1,
            radius_x: 20.0,
            radius_y: 20.0,
            transform: crate::curves::CurveTransform {
                translate_x: 50.0,
                translate_y: 50.0,
                ..Default::default()
            },
        };
        let motion = job(circle, perforated(2.0, 1.0));
        let mut dashes: Vec<f64> = Vec::new();
        let mut at = Point { x: 0.0, y: 0.0 };
        for text in motion.lines().filter(|l| l.contains('X')) {
            let end = text.find('S').unwrap_or(text.len());
            let (x, y) = text[3..end].split_once('Y').unwrap();
            let to = Point {
                x: x.parse().unwrap(),
                y: y.parse().unwrap(),
            };
            let radius = (to.x - 50.0).hypot(to.y - 50.0);
            assert!((radius - 20.0).abs() < 0.03, "{text}: {radius}");
            if text.starts_with("G0") {
                dashes.push(0.0);
            } else {
                *dashes.last_mut().unwrap() += (to.x - at.x).hypot(to.y - at.y);
            }
            at = to;
        }
        dashes.retain(|&length| length > 0.0);
        // 125.66 mm round, so 42 periods of 2.992 mm.
        assert_eq!(dashes.len(), 42);
        for length in dashes {
            assert!((length - 1.995).abs() < 0.01, "{length}");
        }
    }

    #[test]
    fn perforation_applies_to_every_pass_and_after_the_kerf_offset() {
        let (mut document, context) = prepare(
            box_at(10.5, 10.5, 11.0, 7.0),
            CutOptions {
                kerf_enabled: true,
                kerf_distance_mm: 0.5,
                ..perforated(3.0, 2.0)
            },
        );
        document.processing_settings[0].cut.settings.passes = 2;
        let motion = motion(&document, context);
        let (_, passes) = motion.split_once("G0Z3.000\n").unwrap();
        let one = job(box_at(10.0, 10.0, 12.0, 8.0), perforated(3.0, 2.0));
        let one = one.split_once("G0Z3.000\n").unwrap().1;
        // Power is modal: only a gap or a new block makes the job repeat it.
        let again = one.replacen("S10F960", "", 1);
        assert_eq!(passes, format!("{one}{again}"));
    }

    #[test]
    fn kerf_on_a_dense_contour_prepares_quickly() {
        // 32,768 vertices on a 100 mm circle: clearance checking must not be
        // quadratic in the vertex count.
        let n = 32_768;
        let at = |k: usize| {
            let angle = k as f64 * std::f64::consts::TAU / n as f64;
            Point {
                x: 150.0 + 100.0 * angle.cos(),
                y: 150.0 + 100.0 * angle.sin(),
            }
        };
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline {
                contours: vec![OutlineContour {
                    start: at(0),
                    segments: (1..=n)
                        .map(|k| CurveSegment::Line { to: at(k % n) })
                        .collect(),
                    closed: true,
                }],
            },
            transform: Default::default(),
        };
        let (document, context) = prepare(shape, kerf(-0.2));
        let started = std::time::Instant::now();
        let prepared = prepare_ordinary_planar_job(&document, context).unwrap();
        let elapsed = started.elapsed();
        assert!(
            prepared.gcode.contains("G1X249.8Y150"),
            "{}",
            &prepared.gcode[..2000]
        );
        assert!(elapsed.as_secs_f64() < 3.0, "{elapsed:?}");
    }

    #[test]
    fn kerf_offset_cannot_push_a_cut_off_the_bed() {
        let edge = Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 0.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        };
        job(edge.clone(), CutOptions::OFF);
        let document = Document {
            processing_settings: vec![
                ProcessingAssignment {
                    shape_id: 1,
                    active_mode: ProcessingMode::Cut,
                    score: None,
                    cut: Some(ProcessSettings {
                        cut_options: kerf(0.3),
                        ..crate::model::DEFAULT_CUT_PROCESS_SETTINGS
                    }),
                }
                .into(),
            ],
            shapes: vec![edge],
            ..Document::default()
        }
        .with_vector_bindings();
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(3.0),
        };
        assert_eq!(
            prepare_ordinary_planar_job(&document, context).unwrap_err(),
            crate::job::PlanarJobError::OutsideBed {
                object_id: 1,
                overrun_um: 300,
                scan: false
            }
        );
    }

    fn offset_fill(shape: Shape, direction: OffsetDirection) -> String {
        let (mut document, context) = prepare(shape, CutOptions::OFF);
        let binding = &mut document.processing_settings[0];
        binding.active_operation = VectorOperation::Fill;
        binding.fill.settings = FillSettings {
            density_lines_per_cm: 10,
            fill_type: FillType::Offset,
            offset_fill_direction: direction,
            ..FillSettings::default()
        };
        motion(&document, context)
    }

    /// Studio's Offset Fill of the 50.831 mm square at 10 lines/cm
    /// (lasercraft-research:notes/docs/research/studio-ui/cut-fill-bitmap-2026-12.md §2): 26 clockwise
    /// loops 1 mm apart, from a 0.83 mm square at the centre to the outline.
    #[test]
    fn offset_fill_cuts_concentric_loops_from_the_centre_out() {
        let motion = offset_fill(square(), OffsetDirection::InToOut);
        assert!(
            motion.starts_with(
                "G0X59.926Y72.659\nG0Z3.000\nG0X59.926Y72.659\nG1X60.757Y72.659S10F4800\nG1X60.757Y73.491\nG1X59.926Y73.491\nG1X59.926Y72.659\nG0X58.926Y71.659\nG1X61.757Y71.659S10F4800\n"
            ),
            "{motion}"
        );
        assert!(
            motion.ends_with(
                "G0X34.926Y47.659\nG1X85.757Y47.659S10F4800\nG1X85.757Y98.491\nG1X34.926Y98.491\nG1X34.926Y47.659\n"
            ),
            "{motion}"
        );
        let starts: Vec<&str> = motion.lines().filter(|l| l.starts_with("G0X")).collect();
        assert_eq!(starts.len(), 27, "approach and 26 loops");
        let sides: Vec<f64> = motion
            .lines()
            .filter(|l| l.ends_with("F4800"))
            .zip(&starts[1..])
            .map(|(cut, start)| {
                let x = |l: &str| -> f64 {
                    l[l.find('X').unwrap() + 1..l.find('Y').unwrap()]
                        .parse()
                        .unwrap()
                };
                ((x(cut) - x(start)) * 1000.).round() / 1000.
            })
            .collect();
        assert_eq!(sides.first(), Some(&0.831));
        assert!(
            sides.windows(2).all(|w| ((w[1] - w[0]) - 2.).abs() < 1e-9),
            "{sides:?}"
        );
        assert_eq!(sides.last(), Some(&50.831));
        // Outside to Inside cuts the same loops in the opposite order.
        let reversed = offset_fill(square(), OffsetDirection::OutToIn);
        assert!(reversed.starts_with(
            "G0X34.926Y47.659\nG0Z3.000\nG0X34.926Y47.659\nG1X85.757Y47.659S10F4800\n"
        ));
        assert!(reversed.ends_with("G0X59.926Y72.659\nG1X60.757Y72.659S10F4800\nG1X60.757Y73.491\nG1X59.926Y73.491\nG1X59.926Y72.659\n"));
    }

    /// Rings round a hole and inside the outline close in on each other and
    /// end where they meet; nothing is cut inside the hole.
    #[test]
    fn offset_fill_loops_hole_and_outline_separately() {
        let contour = |x0: f64, x1: f64, clockwise: bool| {
            let corners = if clockwise {
                [(x1, x0), (x1, x1), (x0, x1), (x0, x0)]
            } else {
                [(x0, x1), (x1, x1), (x1, x0), (x0, x0)]
            };
            OutlineContour {
                start: Point { x: x0, y: x0 },
                segments: corners
                    .map(|(x, y)| CurveSegment::Line { to: Point { x, y } })
                    .to_vec(),
                closed: true,
            }
        };
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline {
                contours: vec![contour(10.0, 30.0, true), contour(18.0, 22.0, false)],
            },
            transform: Default::default(),
        };
        let motion = offset_fill(shape, OffsetDirection::InToOut);
        let mut corners: Vec<f64> = motion
            .lines()
            .skip(2)
            .filter(|l| l.starts_with("G0X"))
            .map(|l| {
                let (x, y) = l[3..].split_once('Y').unwrap();
                assert_eq!(x, y);
                x.parse().unwrap()
            })
            .collect();
        // Outline loops at 10..13 and hole loops at 18..15: at 4 mm the
        // material between them is used up.
        corners.sort_by(f64::total_cmp);
        assert_eq!(corners, [10., 11., 12., 13., 15., 16., 17., 18.]);
        // Every loop runs clockwise on screen: right along its top side first.
        for line in motion.lines().filter(|l| l.ends_with("F4800")) {
            let (x, y) = line[3..line.find('S').unwrap()].split_once('Y').unwrap();
            let (x, y): (f64, f64) = (x.parse().unwrap(), y.parse().unwrap());
            assert!(x > y, "{line}");
        }
    }

    /// The loops Offset Fill cuts in an outline of axis-aligned rectangles
    /// `[x0, y0, x1, y1]`, the first the outer contour, the rest holes
    /// (or, with `holes` false, more outer contours).
    fn offset_fill_loops(rectangles: &[[f64; 4]]) -> Vec<Vec<Point>> {
        rectangle_loops(rectangles, true)
    }
    fn rectangle_loops(rectangles: &[[f64; 4]], holes: bool) -> Vec<Vec<Point>> {
        let contours = rectangles
            .iter()
            .enumerate()
            .map(|(i, &[x0, y0, x1, y1])| {
                let corners = if i == 0 || !holes {
                    [(x1, y0), (x1, y1), (x0, y1), (x0, y0)]
                } else {
                    [(x0, y1), (x1, y1), (x1, y0), (x0, y0)]
                };
                OutlineContour {
                    start: Point { x: x0, y: y0 },
                    segments: corners
                        .map(|(x, y)| CurveSegment::Line { to: Point { x, y } })
                        .to_vec(),
                    closed: true,
                }
            })
            .collect();
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline { contours },
            transform: Default::default(),
        };
        let point = |line: &str| {
            let end = line.find('S').unwrap_or(line.len());
            let (x, y) = line[3..end].split_once('Y').unwrap();
            Point {
                x: x.parse().unwrap(),
                y: y.parse().unwrap(),
            }
        };
        let mut loops: Vec<Vec<Point>> = Vec::new();
        for line in offset_fill(shape, OffsetDirection::InToOut).lines() {
            if line.starts_with("G0X") {
                loops.push(vec![point(line)]);
            } else if line.starts_with("G1X") {
                loops.last_mut().unwrap().push(point(line));
            }
        }
        loops.retain(|l| l.len() > 1);
        // The job starts each loop nearest the head; compare loops from their
        // lowest corner.
        for l in &mut loops {
            if l.len() > 2 && l.first() == l.last() {
                l.pop();
                let k = (0..l.len())
                    .min_by(|&a, &b| (l[a].x, l[a].y).partial_cmp(&(l[b].x, l[b].y)).unwrap())
                    .unwrap();
                l.rotate_left(k);
                l.push(l[0]);
            }
        }
        loops
    }

    /// Overlapping contours are cut as the one region they fill: no outline
    /// edge runs across the overlap.
    #[test]
    fn offset_fill_cuts_the_outline_of_overlapping_contours_once() {
        let loops = rectangle_loops(&[[10., 10., 30., 30.], [20., 20., 40., 40.]], false);
        let p = |x, y| Point { x, y };
        assert!(
            loops.contains(&vec![
                p(10., 10.),
                p(30., 10.),
                p(30., 20.),
                p(40., 20.),
                p(40., 40.),
                p(20., 40.),
                p(20., 30.),
                p(10., 30.),
                p(10., 10.),
            ]),
            "{loops:?}"
        );
        // Neither square's own outline is cut.
        assert!(
            !loops
                .iter()
                .any(|l| l.contains(&p(30., 30.)) || l.contains(&p(20., 20.))),
            "{loops:?}"
        );
    }

    /// Distance between the segments `a`–`b` and `c`–`d`: zero where they
    /// cross or touch.
    fn segments_distance(a: Point, b: Point, c: Point, d: Point) -> f64 {
        use crate::engraving_geometry::segment_distance;
        let cross =
            |o: Point, p: Point, q: Point| (p.x - o.x) * (q.y - o.y) - (p.y - o.y) * (q.x - o.x);
        let (d1, d2) = (cross(c, d, a), cross(c, d, b));
        let (d3, d4) = (cross(a, b, c), cross(a, b, d));
        if d1 * d2 < 0.0 && d3 * d4 < 0.0 {
            return 0.0;
        }
        segment_distance(a, c, d)
            .min(segment_distance(b, c, d))
            .min(segment_distance(c, a, b))
            .min(segment_distance(d, a, b))
    }

    /// Every loop that is not an outline contour itself keeps at least a
    /// pitch (1 mm here) from every contour along its whole length: no
    /// segment crosses or grazes a hole.
    fn assert_loops_clear(rectangles: &[[f64; 4]]) -> Vec<Vec<Point>> {
        let loops = offset_fill_loops(rectangles);
        let edges: Vec<(Point, Point)> = rectangles
            .iter()
            .flat_map(|&[x0, y0, x1, y1]| {
                let p = |x, y| Point { x, y };
                [
                    (p(x0, y0), p(x1, y0)),
                    (p(x1, y0), p(x1, y1)),
                    (p(x1, y1), p(x0, y1)),
                    (p(x0, y1), p(x0, y0)),
                ]
            })
            .collect();
        let is_contour = |l: &[Point]| {
            rectangles.iter().any(|&[x0, y0, x1, y1]| {
                l.iter()
                    .all(|p| (p.x == x0 || p.x == x1) && (p.y == y0 || p.y == y1))
            })
        };
        for points in loops.iter().filter(|l| !is_contour(l)) {
            for segment in points.windows(2) {
                for &(c, d) in &edges {
                    let gap = segments_distance(segment[0], segment[1], c, d);
                    assert!(gap >= 1. - 0.002, "{segment:?} {gap} from {c:?}-{d:?}");
                }
            }
        }
        loops
    }

    /// A hole close to one outer edge: the first ring cannot run between
    /// them, so it bends round the hole, and the rings still fill the rest of
    /// the shape down to its centre without any segment crossing the hole.
    #[test]
    fn offset_fill_rings_bend_round_a_hole_near_an_edge() {
        let loops = assert_loops_clear(&[[10., 10., 30., 30.], [18., 10.5, 22., 12.]]);
        assert_eq!(loops.len(), 10, "{loops:?}");
        let p = |x, y| Point { x, y };
        assert!(
            loops.contains(&vec![
                p(11., 11.),
                p(17., 11.),
                p(17., 13.),
                p(23., 13.),
                p(23., 11.),
                p(29., 11.),
                p(29., 29.),
                p(11., 29.),
                p(11., 11.),
            ]),
            "{loops:?}"
        );
        // The last ring before the centre vanishes.
        assert_eq!(
            loops[0],
            [
                p(18., 20.),
                p(22., 20.),
                p(22., 22.),
                p(18., 22.),
                p(18., 20.)
            ]
        );
    }

    /// Separate holes' rings grow towards each other, merge into one ring
    /// round both once they meet, and never cross the neighbouring hole.
    #[test]
    fn offset_fill_hole_loops_stay_clear_of_neighbouring_holes() {
        let loops = assert_loops_clear(&[
            [20., 20., 120., 120.],
            [40., 60., 44., 64.],
            [48., 60., 52., 64.],
        ]);
        let bounds = |l: &Vec<Point>| crate::engraving_geometry::point_bounds(l);
        // One ring round each hole, then one round both 2 mm out.
        assert!(loops.iter().any(|l| bounds(l) == [39., 59., 45., 65.]));
        assert!(loops.iter().any(|l| bounds(l) == [47., 59., 53., 65.]));
        assert!(loops.iter().any(|l| bounds(l) == [38., 58., 54., 66.]));
    }
}
