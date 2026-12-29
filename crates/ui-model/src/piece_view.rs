//! What the 3D preview shows: which sheet, and which of its pieces where.
use crate::solid_view::Solid;
use lasercraft_model::engraving_geometry::point_bounds;
use lasercraft_model::model::{Document, Point};
use lasercraft_model::output::OutputScope;
use lasercraft_plan::finished_piece::{FinishedPiece, PartKind};

/// Used when neither the material nor the person says how thick the sheet is.
pub const ASSUMED_THICKNESS_MM: f64 = 3.0;
pub const SIZE_MM: std::ops::RangeInclusive<f64> = 1.0..=3000.0;
pub const THICKNESS_MM: std::ops::RangeInclusive<f64> = 0.05..=100.0;

/// How far parts move out, as a share of their way from the middle.
const SPREAD: f32 = 0.15;

/// Where a measure of the sheet comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Typed,
    /// The marked area, or the thickness of the sheet's material.
    Known,
    /// The whole bed, or the usual thickness.
    Assumed,
}

/// What the person typed; it lives with the window and is never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Typed {
    pub size: Option<(f64, f64)>,
    pub thickness: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub outline: Vec<Point>,
    pub thickness_mm: f64,
    pub size_from: Source,
    pub thickness_from: Source,
}

fn rectangle(x: f64, y: f64, width: f64, height: f64) -> Vec<Point> {
    let corners = [
        (x, y),
        (x + width, y),
        (x + width, y + height),
        (x, y + height),
    ];
    corners.map(|(x, y)| Point { x, y }).to_vec()
}

impl Sheet {
    /// The sheet for `document`: as typed, else as marked, else the bed.
    pub fn new(document: &Document, marked: Option<Vec<Point>>, typed: Typed) -> Self {
        let (outline, size_from) = match (typed.size, marked) {
            (Some((width, height)), _) => {
                // Nobody said where it lies: put the design in the middle.
                let mut ends = [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ];
                for shape in document.output_shapes(OutputScope::PRIMARY) {
                    let (x, y, w, h) = shape.bounds();
                    ends = [
                        ends[0].min(x),
                        ends[1].min(y),
                        ends[2].max(x + w),
                        ends[3].max(y + h),
                    ];
                }
                if ends[0] > ends[2] {
                    ends = [0.0, 0.0, document.width_mm, document.height_mm];
                }
                let x = f64::midpoint(ends[0], ends[2]) - width / 2.0;
                let y = f64::midpoint(ends[1], ends[3]) - height / 2.0;
                (rectangle(x, y, width, height), Source::Typed)
            }
            (None, Some(marked)) => (marked, Source::Known),
            (None, None) => (
                rectangle(0.0, 0.0, document.width_mm, document.height_mm),
                Source::Assumed,
            ),
        };
        let known = document
            .material_contexts
            .iter()
            .find(|context| context.scope == OutputScope::PRIMARY)
            .map(|context| context.effective_thickness_mm)
            .filter(|mm| *mm > 0.0)
            .or_else(|| {
                let materials = document.layers.iter().filter_map(|l| l.material.as_ref());
                materials
                    .filter_map(|m| m.thickness_mm)
                    .find(|mm| *mm > 0.0)
            });
        let (thickness_mm, thickness_from) = match (typed.thickness, known) {
            (Some(mm), _) => (mm, Source::Typed),
            (None, Some(mm)) => (mm, Source::Known),
            (None, None) => (ASSUMED_THICKNESS_MM, Source::Assumed),
        };
        Self {
            outline,
            thickness_mm,
            size_from,
            thickness_from,
        }
    }

    /// Left, top, right and bottom.
    pub fn ends(&self) -> [f64; 4] {
        point_bounds(&self.outline)
    }

    pub fn size(&self) -> (f64, f64) {
        let [left, top, right, bottom] = self.ends();
        (right - left, bottom - top)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CutOut {
    #[default]
    InPlace,
    /// Parts above the sheet, the waste from inside them below it.
    Apart,
    Hidden,
}

impl CutOut {
    pub const ALL: [Self; 3] = [Self::InPlace, Self::Apart, Self::Hidden];

    pub fn next(self) -> Self {
        match self {
            Self::InPlace => Self::Apart,
            Self::Apart => Self::Hidden,
            Self::Hidden => Self::InPlace,
        }
    }
}

fn solid<'a>(outlines: impl Iterator<Item = &'a Vec<Point>>, lift: f32, shift: [f32; 2]) -> Solid {
    let ring = |points: &Vec<Point>| points.iter().map(|p| [p.x as f32, p.y as f32]).collect();
    Solid {
        outlines: outlines.map(ring).collect(),
        lift,
        shift,
    }
}

/// The pieces to draw at `progress`, from 0 to 1. Without the `leftover`
/// sheet, what tabs hold in it is still shown.
pub fn solids(piece: &FinishedPiece, progress: f64, cut_out: CutOut, leftover: bool) -> Vec<Solid> {
    let at = piece.at(progress);
    let [left, top, right, bottom] = point_bounds(&piece.sheet);
    let apart = ((right - left).hypot(bottom - top) * 0.14) as f32;
    // Before anything is free there is only the sheet.
    let hide_sheet = !leftover && (at.len() > 1 || progress >= 1.0 && !piece.held.is_empty());
    let mut solids = Vec::with_capacity(at.len());
    for (index, outlines) in &at {
        let lift = match piece.parts[*index].kind {
            PartKind::Leftover if hide_sheet => continue,
            PartKind::Leftover => 0.0,
            PartKind::Offcut if hide_sheet => continue,
            PartKind::Part if cut_out == CutOut::InPlace => 0.0,
            PartKind::Offcut if cut_out == CutOut::InPlace => 0.0,
            _ if cut_out == CutOut::Hidden => continue,
            PartKind::Part => apart,
            PartKind::Offcut => -apart,
        };
        let mut shift = [0.0; 2];
        if lift != 0.0 {
            // Away from the middle of the sheet, so neighbours part too.
            let [a, b, c, d] = point_bounds(&piece.parts[*index].outline);
            shift = [
                (f64::midpoint(a, c) - f64::midpoint(left, right)) as f32 * SPREAD,
                (f64::midpoint(b, d) - f64::midpoint(top, bottom)) as f32 * SPREAD,
            ];
        }
        solids.push(solid(outlines.iter(), lift, shift));
    }
    if hide_sheet {
        for held in &piece.held {
            if piece.parts[held.held_by].kind == PartKind::Leftover {
                let outlines = std::iter::once(&held.outline).chain(&held.openings);
                solids.push(solid(outlines, 0.0, [0.0; 2]));
            }
        }
    }
    solids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sheet_is_typed_marked_or_the_bed() {
        let document = Document::default();
        let bed = Sheet::new(&document, None, Typed::default());
        assert_eq!(bed.size(), (document.width_mm, document.height_mm));
        assert_eq!(
            (bed.size_from, bed.thickness_from, bed.thickness_mm),
            (Source::Assumed, Source::Assumed, ASSUMED_THICKNESS_MM)
        );
        let marked = rectangle(20., 30., 100., 50.);
        let known = Sheet::new(&document, Some(marked.clone()), Typed::default());
        assert_eq!(
            (known.outline, known.size_from),
            (marked.clone(), Source::Known)
        );
        let typed = Typed {
            size: Some((80., 60.)),
            thickness: Some(5.),
        };
        let typed = Sheet::new(&document, Some(marked), typed);
        assert_eq!((typed.size(), typed.thickness_mm), ((80., 60.), 5.));
        assert_eq!(
            (typed.size_from, typed.thickness_from),
            (Source::Typed, Source::Typed)
        );
    }

    #[test]
    fn the_thickness_is_the_materials() {
        let context = lasercraft_model::material_context::MaterialContext {
            effective_thickness_mm: 4.,
            ..Default::default()
        };
        let document = Document {
            material_contexts: vec![context],
            ..Default::default()
        };
        let sheet = Sheet::new(&document, None, Typed::default());
        assert_eq!(
            (sheet.thickness_mm, sheet.thickness_from),
            (4., Source::Known)
        );
    }
}
