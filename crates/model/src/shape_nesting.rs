//! Nesting inside any closed shape: parts are packed by their outlines into a
//! sheet of any form, clear of its holes and of other artwork lying on it.
//!
//! The sheet is laid out as a grid of fine cells. A cell is free only when all
//! of it lies in the sheet; a part takes
//! every cell its outline touches, grown by half the spacing. A part therefore
//! never comes closer to another than the spacing, or to the edge than half of
//! it, and loses at most about a cell. Taken
//! cells stay taken, so each part and angle is swept over the sheet only once
//! however many copies are made.
use crate::composition::{self, CompositionError, SelectionTarget};
use crate::model::{Document, MAX_SHAPES, Point, Shape};
use crate::nesting::{MAX_SPACING_MM, NestDirection, convex_hull, min_area_angle, rotation};
use crate::path_ops::{world_curves, world_path};
use kurbo::{Affine, PathEl, Point as P};
use serde::Serialize;

/// Most parts, originals and copies, one nesting places.
pub const MAX_NESTED_PARTS: u32 = 500;
/// Curves are flattened this finely (mm); curved outlines allow for it.
const FLAT_MM: f64 = 0.02;
/// Lengths this small (mm) are rounding.
const EPS: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeNestOptions {
    /// The id of the closed shape to fill.
    pub sheet: u64,
    pub spacing_mm: f64,
    pub rotate: bool,
    pub direction: NestDirection,
    /// How many of each part; `None` fills the sheet.
    pub copies: Option<u32>,
}

/// One part on the sheet: turned by `degrees` about `center`, then moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapePlacement {
    pub target: SelectionTarget,
    /// The selected object itself, not a copy of it.
    pub original: bool,
    pub degrees: f64,
    pub center: Point,
    pub dx: f64,
    pub dy: f64,
}

impl ShapePlacement {
    pub fn affine(&self) -> Affine {
        Affine::translate((self.dx, self.dy)) * rotation(self.center, self.degrees)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeNestPlan {
    pub placements: Vec<ShapePlacement>,
    /// Parts for which there was no room, and how many of each are missing.
    pub missing: Vec<Missing>,
    /// Share of the sheet the parts cover, in percent.
    pub used_percent: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Missing {
    pub target: SelectionTarget,
    pub count: u32,
}

fn invalid(message: impl Into<String>) -> CompositionError {
    CompositionError::validation(message)
}

/// Rows of cells, one bit each.
#[derive(Clone)]
struct Cells {
    columns: usize,
    rows: Vec<Vec<u64>>,
}

impl Cells {
    fn new(columns: usize, rows: usize) -> Self {
        // One spare word, so a shifted part may read past the last column.
        let words = columns / 64 + 2;
        Self {
            columns,
            rows: vec![vec![0; words]; rows],
        }
    }
    /// Set the cells from `from` to `to` of `row`, cut to the grid.
    fn set(&mut self, row: i64, from: i64, to: i64) {
        let Some(bits) = usize::try_from(row).ok().and_then(|r| self.rows.get_mut(r)) else {
            return;
        };
        let (from, to) = (from.max(0), to.min(self.columns as i64 - 1));
        for column in from..=to {
            bits[column as usize / 64] |= 1 << (column % 64);
        }
    }
    fn count(&self) -> u64 {
        (self.rows.iter().flatten())
            .map(|w| u64::from(w.count_ones()))
            .sum()
    }
    /// Whether `part`, its first cell at (`x`, `y`), meets a set cell here.
    fn meets(&self, part: &Self, x: usize, y: usize) -> bool {
        let (word, shift) = (x / 64, x % 64);
        part.rows.iter().zip(&self.rows[y..]).any(|(part, bits)| {
            part.iter().enumerate().any(|(i, w)| {
                let at = |i: usize| bits.get(i).copied().unwrap_or(u64::MAX);
                *w != 0
                    && (at(word + i) & (w << shift) != 0
                        || (shift != 0 && at(word + i + 1) & (w >> (64 - shift)) != 0))
            })
        })
    }
    fn add(&mut self, part: &Self, x: usize, y: usize) {
        let (word, shift) = (x / 64, x % 64);
        for (part, bits) in part.rows.iter().zip(&mut self.rows[y..]) {
            for (i, w) in part.iter().enumerate().filter(|(_, w)| **w != 0) {
                bits[word + i] |= w << shift;
                if shift != 0 && w >> (64 - shift) != 0 {
                    bits[word + i + 1] |= w >> (64 - shift);
                }
            }
        }
    }
}

/// Flattened outlines and whether any of them was curved.
#[derive(Clone, Default)]
struct Lines {
    lines: Vec<Vec<P>>,
    curved: bool,
}

impl Lines {
    fn add(&mut self, path: &kurbo::BezPath) {
        self.curved |= (path.elements().iter())
            .any(|el| matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..)));
        let lines = &mut self.lines;
        kurbo::flatten(path, FLAT_MM, |el| match el {
            PathEl::MoveTo(p) => lines.push(vec![p]),
            PathEl::LineTo(p) => {
                if let Some(line) = lines.last_mut() {
                    line.push(p);
                }
            }
            PathEl::ClosePath => {
                if let Some(line) = lines.last_mut() {
                    line.push(line[0]);
                }
            }
            _ => {}
        });
    }
    fn of(document: &Document, ids: &[u64]) -> Self {
        let mut out = Self::default();
        for shape in document.shapes.iter().filter(|s| ids.contains(&s.id())) {
            match world_curves(shape) {
                Ok(path) => out.add(&path),
                // A bitmap's box stands in for its outline.
                Err(_) => {
                    let (x, y, w, h) = shape.bounds();
                    let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)];
                    out.lines.push(corners.map(P::from).to_vec());
                }
            }
        }
        out
    }
    fn turned(&self, affine: Affine) -> Self {
        Self {
            lines: (self.lines.iter())
                .map(|line| line.iter().map(|p| affine * *p).collect())
                .collect(),
            curved: self.curved,
        }
    }
    /// Left, top, right and bottom.
    fn bounds(&self) -> [f64; 4] {
        self.lines.iter().flatten().fold(
            [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ],
            |[l, t, r, b], p| [l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)],
        )
    }
    fn slack(&self) -> f64 {
        if self.curved { FLAT_MM } else { 0. }
    }
}

/// Where cells lie: the corner of the first one and their size.
#[derive(Clone, Copy)]
struct Grid {
    x: f64,
    y: f64,
    cell: f64,
}

impl Grid {
    /// Set the cells whose centre is inside `lines` taken together, filled
    /// nonzero.
    fn fill(&self, cells: &mut Cells, lines: &[Vec<P>]) {
        for row in 0..cells.rows.len() {
            let y = self.y + (row as f64 + 0.5) * self.cell;
            let mut hits: Vec<(f64, i32)> = Vec::new();
            for line in lines {
                let closing = line.last().zip(line.first()).map(|(a, b)| (*a, *b));
                for (a, b) in line.windows(2).map(|w| (w[0], w[1])).chain(closing) {
                    if (a.y <= y) != (b.y <= y) {
                        let x = a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y);
                        hits.push((x, if b.y > a.y { 1 } else { -1 }));
                    }
                }
            }
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            for pair in hits.windows(2) {
                winding += pair[0].1;
                if winding != 0 {
                    let column = |x: f64| (x - self.x) / self.cell - 0.5;
                    let from = (column(pair[0].0) - EPS).ceil() as i64;
                    cells.set(row as i64, from, (column(pair[1].0) + EPS).floor() as i64);
                }
            }
        }
    }

    /// Set every cell closer than `radius` to `lines`.
    fn stroke(&self, cells: &mut Cells, lines: &[Vec<P>], radius: f64) {
        let index = |v: f64, origin: f64| ((v - origin) / self.cell).floor() as i64;
        for (a, b) in lines
            .iter()
            .flat_map(|l| l.windows(2))
            .map(|w| (w[0], w[1]))
        {
            let (top, bottom) = (a.y.min(b.y) - radius, a.y.max(b.y) + radius);
            let first = index(top + EPS, self.y).max(0);
            let last = index(bottom - EPS, self.y).min(cells.rows.len() as i64 - 1);
            for row in first..=last {
                let y0 = (self.y + row as f64 * self.cell).max(top);
                let y1 = (self.y + (row + 1) as f64 * self.cell).min(bottom);
                let right = reach(a, b, radius, y0, y1);
                let mirror = |p: P| P::new(-p.x, p.y);
                let left = -reach(mirror(a), mirror(b), radius, y0, y1);
                let columns = (index(left + EPS, self.x), index(right - EPS, self.x));
                cells.set(row, columns.0, columns.1);
            }
        }
    }
}

/// How far right the points within `radius` of segment `a` to `b` reach
/// between the heights `y0` and `y1`.
fn reach(a: P, b: P, radius: f64, y0: f64, y1: f64) -> f64 {
    // The right side bulges most level with the end further right; elsewhere
    // the nearest height counts.
    let furthest = if a.x >= b.x { a.y } else { b.y };
    let y = furthest.clamp(y0, y1);
    let round = |c: P| {
        let d = radius * radius - (y - c.y) * (y - c.y);
        (d >= 0.).then(|| c.x + d.sqrt())
    };
    let d = b - a;
    let length = d.hypot();
    let side = (length > 0. && d.y != 0.).then(|| {
        // The edge moved right by the radius, where it passes `y`.
        let normal = kurbo::Vec2::new(d.y.abs(), -d.x * d.y.signum()) / length * radius;
        let (p, q) = (a + normal, b + normal);
        let t = (y - p.y) / (q.y - p.y);
        (0. ..=1.).contains(&t).then_some(p.x + (q.x - p.x) * t)
    });
    [round(a), round(b), side.flatten()]
        .into_iter()
        .flatten()
        .fold(f64::NEG_INFINITY, f64::max)
}

/// A part at one angle.
struct Turned {
    degrees: f64,
    cells: Cells,
    /// The spot of its first cell when it is not moved.
    x: f64,
    y: f64,
    /// Every spot before this one is known to be taken.
    next: usize,
}

struct Part {
    target: SelectionTarget,
    center: Point,
    shapes: usize,
    area: f64,
    turns: Vec<Turned>,
}

fn columns(length: f64, cell: f64) -> usize {
    ((length - EPS) / cell).ceil().max(1.) as usize
}

fn part(
    document: &Document,
    target: SelectionTarget,
    options: &ShapeNestOptions,
    cell: f64,
) -> Result<Part, CompositionError> {
    let ids = composition::resolve_targets(document, &[target])?;
    let lines = Lines::of(document, &ids);
    let [l, t, r, b] = lines.bounds();
    if ![l, t, r, b].iter().all(|v| v.is_finite()) {
        return Err(invalid("An object has no measurable size"));
    }
    let center = Point {
        x: (l + r) / 2.,
        y: (t + b) / 2.,
    };
    let mut angles = vec![0.];
    if options.rotate {
        angles.extend([90., 180., 270.]);
        let points = lines
            .lines
            .iter()
            .flatten()
            .map(|p| Point { x: p.x, y: p.y });
        if let Some(tight) =
            min_area_angle(&convex_hull(points.collect())).filter(|a| a.abs() > 0.01)
        {
            angles.extend([0., 90., 180., 270.].map(|a| a + tight));
        }
    }
    let radius = options.spacing_mm / 2. + lines.slack();
    let mut area = 0.;
    let turns = angles
        .into_iter()
        .map(|degrees| {
            let lines = lines.turned(rotation(center, degrees));
            let [l, t, r, b] = lines.bounds();
            let grid = Grid {
                x: l - radius,
                y: t - radius,
                cell,
            };
            let mut cells = Cells::new(
                columns(r - l + 2. * radius, cell),
                columns(b - t + 2. * radius, cell),
            );
            // Each outline on its own, so nothing is nested in a part's holes.
            for line in &lines.lines {
                grid.fill(&mut cells, std::slice::from_ref(line));
            }
            if degrees == 0. {
                area = cells.count() as f64 * cell * cell;
            }
            grid.stroke(&mut cells, &lines.lines, radius);
            Turned {
                degrees,
                cells,
                x: grid.x,
                y: grid.y,
                next: 0,
            }
        })
        .collect();
    Ok(Part {
        target,
        center,
        shapes: ids.len(),
        area,
        turns,
    })
}

/// The turn of a part, and the column and row of its first cell.
type Spot = (usize, usize, usize);

/// Where one more of `part` goes: the angle and its first cell. Of the angles
/// that fit, the one that ends nearest the start of the sheet wins.
fn spot(part: &mut Part, taken: &Cells, direction: NestDirection) -> Option<Spot> {
    let mut best: Option<((usize, usize), Spot)> = None;
    for (index, turn) in part.turns.iter_mut().enumerate() {
        let (w, h) = (turn.cells.columns, turn.cells.rows.len());
        if w > taken.columns || h > taken.rows.len() {
            continue;
        }
        let (across, down) = (taken.columns - w + 1, taken.rows.len() - h + 1);
        let at = |i: usize| match direction {
            NestDirection::Horizontal => (i % across, i / across),
            NestDirection::Vertical => (i / down, i % down),
        };
        while turn.next < across * down {
            let (x, y) = at(turn.next);
            if !taken.meets(&turn.cells, x, y) {
                break;
            }
            turn.next += 1;
        }
        if turn.next < across * down {
            let (x, y) = at(turn.next);
            let end = match direction {
                NestDirection::Horizontal => (y + h, x + w),
                NestDirection::Vertical => (x + w, y + h),
            };
            if best.is_none_or(|(so_far, _)| end < so_far) {
                best = Some((end, (index, x, y)));
            }
        }
    }
    best.map(|(_, spot)| spot)
}

/// Plan nesting `targets`, the sheet itself left out, inside the sheet.
pub fn shape_nest_plan(
    document: &Document,
    targets: &[SelectionTarget],
    options: &ShapeNestOptions,
) -> Result<ShapeNestPlan, CompositionError> {
    if !(0. ..=MAX_SPACING_MM).contains(&options.spacing_mm) {
        return Err(invalid(format!(
            "Spacing must be between 0 and {MAX_SPACING_MM} mm"
        )));
    }
    if options
        .copies
        .is_some_and(|n| n == 0 || n > MAX_NESTED_PARTS)
    {
        return Err(invalid("Nest 1 to 500 of each part"));
    }
    let sheet = (document.shapes.iter())
        .find(|s| s.id() == options.sheet)
        .filter(|s| !matches!(s, Shape::Text { .. } | Shape::Code { .. }))
        .and_then(|s| world_path(s).ok())
        .ok_or_else(|| invalid("Choose a closed shape as the sheet"))?;
    let mut roots = composition::normalize_targets(document, targets)?;
    roots.retain(|t| *t != SelectionTarget::Shape { id: options.sheet });
    if roots.is_empty() {
        return Err(invalid("Select something to nest besides the sheet"));
    }
    let nested = composition::resolve_targets(document, &roots)?;
    if nested.contains(&options.sheet) {
        return Err(invalid("The sheet can't be part of a nested group"));
    }
    let mut outline = Lines::default();
    outline.add(&sheet);
    let [left, top, right, bottom] = outline.bounds();
    let cell = ((right - left).max(bottom - top) / 1000.).clamp(0.1, 0.5);
    let grid = Grid {
        x: left,
        y: top,
        cell,
    };
    let mut free = Cells::new(columns(right - left, cell), columns(bottom - top, cell));
    grid.fill(&mut free, &outline.lines);
    let sheet_area = free.count() as f64 * cell * cell;
    if sheet_area == 0. {
        return Err(invalid("The sheet has no room inside"));
    }
    let mut taken = free;
    for word in taken.rows.iter_mut().flatten() {
        *word = !*word;
    }
    let half = options.spacing_mm / 2.;
    grid.stroke(&mut taken, &outline.lines, outline.slack());
    // Artwork that lies on the sheet and is not being nested stays clear.
    for shape in &document.shapes {
        let (x, y, w, h) = shape.bounds();
        let on = x >= left - EPS && y >= top - EPS && x + w <= right + EPS && y + h <= bottom + EPS;
        if on && shape.id() != options.sheet && !nested.contains(&shape.id()) {
            let lines = Lines::of(document, &[shape.id()]);
            for line in &lines.lines {
                grid.fill(&mut taken, std::slice::from_ref(line));
            }
            grid.stroke(&mut taken, &lines.lines, half + lines.slack());
        }
    }

    let mut parts = (roots.iter())
        .map(|&root| part(document, root, options, cell))
        .collect::<Result<Vec<_>, _>>()?;
    // Large parts first; the order of the selection settles ties.
    parts.sort_by(|a, b| b.area.total_cmp(&a.area));
    let mut plan = ShapeNestPlan {
        placements: Vec::new(),
        missing: Vec::new(),
        used_percent: 0.,
    };
    let mut room = MAX_SHAPES - document.shapes.len().min(MAX_SHAPES);
    let mut used = 0.;
    let mut place = |part: &mut Part, original: bool, plan: &mut ShapeNestPlan| {
        if plan.placements.len() >= MAX_NESTED_PARTS as usize || (!original && room < part.shapes) {
            return false;
        }
        let Some((index, x, y)) = spot(part, &taken, options.direction) else {
            return false;
        };
        let turn = &part.turns[index];
        taken.add(&turn.cells, x, y);
        if !original {
            room -= part.shapes;
        }
        used += part.area;
        plan.placements.push(ShapePlacement {
            target: part.target,
            original,
            degrees: turn.degrees,
            center: part.center,
            dx: left + x as f64 * cell - turn.x,
            dy: top + y as f64 * cell - turn.y,
        });
        true
    };
    let mut fits = Vec::with_capacity(parts.len());
    for part in &mut parts {
        let wanted = options.copies.unwrap_or(1);
        let placed = (0..wanted)
            .take_while(|n| place(part, *n == 0, &mut plan))
            .count() as u32;
        if placed < wanted {
            plan.missing.push(Missing {
                target: part.target,
                count: wanted - placed,
            });
        }
        fits.push(placed == wanted);
    }
    // One more of each in turn, until nothing fits any more.
    while options.copies.is_none() && fits.contains(&true) {
        for (part, fits) in parts.iter_mut().zip(&mut fits) {
            *fits = *fits && place(part, false, &mut plan);
        }
    }
    if plan.placements.is_empty() {
        return Err(invalid("None of the parts fits in the sheet"));
    }
    plan.used_percent = (100. * used / sheet_area).min(100.);
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::CurveTransform;
    use kurbo::Shape as _;

    fn rectangle(id: u64, x: f64, y: f64, width: f64, height: f64) -> Shape {
        Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x,
            y,
            width,
            height,
            transform: Default::default(),
        }
    }
    fn disk(id: u64, x: f64, y: f64, radius: f64) -> Shape {
        Shape::Ellipse {
            id,
            radius_x: radius,
            radius_y: radius,
            transform: CurveTransform {
                translate_x: x,
                translate_y: y,
                ..Default::default()
            },
        }
    }
    fn document(shapes: Vec<Shape>) -> Document {
        Document {
            shapes,
            ..Default::default()
        }
    }
    fn options(copies: Option<u32>, spacing_mm: f64) -> ShapeNestOptions {
        ShapeNestOptions {
            sheet: 1,
            spacing_mm,
            rotate: false,
            direction: NestDirection::Horizontal,
            copies,
        }
    }
    fn plan(d: &Document, ids: &[u64], options: ShapeNestOptions) -> ShapeNestPlan {
        let targets: Vec<_> = ids
            .iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect();
        shape_nest_plan(d, &targets, &options).unwrap()
    }
    /// The nested outlines, flattened, where the plan puts them.
    fn placed(d: &Document, plan: &ShapeNestPlan) -> Vec<Vec<P>> {
        (plan.placements.iter())
            .map(|p| {
                let ids = composition::resolve_targets(d, &[p.target]).unwrap();
                let lines = Lines::of(d, &ids).turned(p.affine());
                lines.lines.concat()
            })
            .collect()
    }
    /// The shortest distance between two flattened outlines.
    fn gap(a: &[P], b: &[P]) -> f64 {
        use kurbo::ParamCurveNearest;
        let near = |a: &[P], b: &[P]| {
            a.iter()
                .flat_map(|p| b.windows(2).map(|w| (*p, kurbo::Line::new(w[0], w[1]))))
                .map(|(p, line)| line.nearest(p, 1e-9).distance_sq.sqrt())
                .fold(f64::INFINITY, f64::min)
        };
        near(a, b).min(near(b, a))
    }

    #[test]
    fn squares_fill_a_square_sheet_completely() {
        let d = document(vec![
            rectangle(1, 0., 0., 100., 100.),
            rectangle(2, 200., 0., 10., 10.),
        ]);
        let full = plan(&d, &[1, 2], options(None, 0.));
        assert_eq!(full.placements.len(), 100);
        assert!((full.used_percent - 100.).abs() < 1e-6);
        assert_eq!(full.placements.iter().filter(|p| p.original).count(), 1);
        // 2 mm apart, 1 mm from the edge: 8 in a row.
        assert_eq!(plan(&d, &[2], options(None, 2.)).placements.len(), 64);
        let some = plan(&d, &[2], options(Some(7), 2.));
        assert_eq!((some.placements.len(), some.missing.len()), (7, 0));
        let many = plan(&d, &[2], options(Some(70), 2.));
        assert_eq!(many.placements.len(), 64);
        assert_eq!(many.missing[0].count, 6);
    }

    #[test]
    fn parts_keep_their_distance_from_a_round_sheet_its_hole_and_each_other() {
        // A ring as the sheet: a hole of its own; and a square lying on it.
        let circle = |r: f64| kurbo::Circle::new((100., 100.), r).to_path(1e-4);
        let mut ring = circle(60.);
        ring.extend(circle(20.).reverse_subpaths());
        let outline = crate::compound::CompoundOutline {
            contours: crate::path_ops::path_contours(&ring).unwrap(),
        };
        let sheet = Shape::Outline {
            id: 1,
            outline,
            transform: Default::default(),
        };
        let triangle = Shape::Path {
            id: 2,
            points: [(200., 0.), (218., 4.), (205., 15.), (200., 0.)]
                .map(|(x, y)| Point { x, y })
                .to_vec(),
            transform: Default::default(),
        };
        let d = document(vec![
            sheet,
            triangle,
            disk(3, 230., 20., 6.),
            rectangle(4, 100., 145., 8., 8.),
        ]);
        for direction in [NestDirection::Horizontal, NestDirection::Vertical] {
            let plan = plan(
                &d,
                &[2, 3],
                ShapeNestOptions {
                    rotate: true,
                    direction,
                    ..options(None, 1.5)
                },
            );
            assert!(plan.placements.len() > 25, "{}", plan.placements.len());
            assert!(plan.used_percent > 45. && plan.used_percent < 100.);
            let parts = placed(&d, &plan);
            let square = Lines::of(&d, &[4]).lines.concat();
            for (i, part) in parts.iter().enumerate() {
                for p in part {
                    let from = p.distance(P::new(100., 100.));
                    assert!((20.75 - 1e-3..=59.25 + 1e-3).contains(&from), "{from}");
                }
                for other in parts[..i].iter().chain([&square]) {
                    assert!(gap(part, other) >= 1.5 - 1e-3, "{}", gap(part, other));
                }
            }
        }
    }

    #[test]
    fn turning_helps_and_what_does_not_fit_is_reported() {
        let d = document(vec![
            rectangle(1, 0., 0., 20., 80.),
            rectangle(2, 100., 0., 70., 15.),
            rectangle(3, 100., 50., 30., 30.),
        ]);
        let upright = options(Some(1), 0.);
        let turned = ShapeNestOptions {
            rotate: true,
            ..upright
        };
        let targets = [2, 3].map(|id| SelectionTarget::Shape { id });
        let none = shape_nest_plan(&d, &targets, &upright).unwrap_err();
        assert!(none.to_string().contains("None of the parts"), "{none}");
        let one = plan(&d, &[2, 3], turned);
        assert_eq!(one.placements.len(), 1);
        assert_eq!(one.placements[0].degrees.rem_euclid(180.), 90.);
        assert_eq!(one.missing[0].target, targets[1]);
        for (sheet, nest, spacing, copies, reason) in [
            (99, vec![targets[0]], 0., Some(1), "closed shape"),
            (2, vec![targets[0]], 0., Some(1), "besides the sheet"),
            (1, vec![targets[0]], -1., Some(1), "Spacing"),
            (1, vec![targets[0]], 0., Some(0), "1 to 500"),
        ] {
            let options = ShapeNestOptions {
                sheet,
                spacing_mm: spacing,
                copies,
                ..upright
            };
            let error = shape_nest_plan(&d, &nest, &options).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }
}
