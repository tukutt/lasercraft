//! Print and Cut: move the design so that two points of it lie on two points
//! marked on the material, as when cutting round a print or going back to a
//! part that was moved. Two marks give the position and the rotation, and the
//! size if asked; how far apart they are on each side tells how well they
//! were marked.
use crate::model::{Document, DocumentError, Point};
use crate::output::OutputScope;
use kurbo::{Affine, Vec2};
use serde::Serialize;

/// Marks closer than this make a small error in one a large rotation.
pub const MIN_DISTANCE_MM: f64 = 20.;
/// Marks whose distance differs by more than this share of it are not the same
/// two marks: a printer or a careful hand is well within it.
pub const MAX_DIFFERENCE: f64 = 0.03;
/// Finding a mark with the crosshair is this uncertain at best.
const MARKING_MM: f64 = 0.2;
/// Rounding at the edge of the bed is not past it.
const EDGE_MM: f64 = 1e-6;

/// How a design meets two marks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct MarkFit {
    pub design_distance_mm: f64,
    pub measured_distance_mm: f64,
    /// How far each mark of the design ends from the point marked for it. With
    /// scaling both meet, so this says nothing about how well they were marked.
    pub error_mm: f64,
    /// Clockwise on the canvas, from -180 to 180.
    pub rotation_degrees: f64,
    /// 1 unless scaling was asked for.
    pub scale: f64,
    #[serde(skip)]
    pub affine: Affine,
}

fn vec(p: Point) -> Vec2 {
    Vec2::new(p.x, p.y)
}

/// The move that puts the marks of `design` on those of `measured`, the first
/// on the first: the middle between them on the middle, then turned, and scaled
/// if `scale`. The error left is shared equally by the two marks.
pub fn fit(
    design: [Point; 2],
    measured: [Point; 2],
    scale: bool,
) -> Result<MarkFit, DocumentError> {
    let [a, b] = design.map(vec);
    let [p, q] = measured.map(vec);
    if ![a, b, p, q]
        .iter()
        .all(|v| v.x.abs() <= 1e6 && v.y.abs() <= 1e6)
    {
        return Err("A mark is not a place on the bed".into());
    }
    let (drawn, found) = (b - a, q - p);
    let (drawn_mm, found_mm) = (drawn.hypot(), found.hypot());
    for (length, place) in [(drawn_mm, "in the design"), (found_mm, "on the material")] {
        if length < MIN_DISTANCE_MM {
            return Err(format!(
                "The two marks {place} are {length:.1} mm apart; choose marks at least {MIN_DISTANCE_MM} mm apart"
            )
            .into());
        }
    }
    let difference = (found_mm - drawn_mm).abs();
    if difference > drawn_mm * MAX_DIFFERENCE + MARKING_MM {
        return Err(format!(
            "The marks are {drawn_mm:.1} mm apart in the design and {found_mm:.1} mm on the material; check that they are the same two marks"
        )
        .into());
    }
    let angle = drawn.cross(found).atan2(drawn.dot(found));
    let factor = if scale { found_mm / drawn_mm } else { 1. };
    let affine = Affine::translate((p + q) / 2.)
        * Affine::rotate(angle)
        * Affine::scale(factor)
        * Affine::translate(-(a + b) / 2.);
    Ok(MarkFit {
        design_distance_mm: drawn_mm,
        measured_distance_mm: found_mm,
        error_mm: if scale { 0. } else { difference / 2. },
        rotation_degrees: angle.to_degrees(),
        scale: factor,
        affine,
    })
}

impl Document {
    /// The whole design moved by `fit`. Refused when something that is output
    /// would then go past the edge of the bed, where the job would cut it off.
    pub fn aligned_to_marks(&self, fit: &MarkFit) -> Result<Self, DocumentError> {
        if self.shapes.is_empty() {
            return Err("There is nothing to align".into());
        }
        if !self.locked_shape_ids.is_empty() {
            return Err("Unlock every object first; the whole design moves".into());
        }
        let mut next = self.clone();
        for shape in &mut next.shapes {
            shape.retransform(fit.affine)?;
        }
        for line in &mut next.construction.lines {
            *line = line.transformed(fit.affine);
        }
        let masked = next.masked()?;
        let worst = masked
            .output_shapes(OutputScope::PRIMARY)
            .map(|shape| {
                let (x, y, width, height) = shape.bounds();
                let past = (-x)
                    .max(-y)
                    .max(x + width - self.width_mm)
                    .max(y + height - self.height_mm);
                (shape.id(), past)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((id, past)) = worst.filter(|(_, past)| *past > EDGE_MM) {
            return Err(format!(
                "Object #{id} would go {past:.1} mm past the edge of the bed; move the material and mark it again"
            )
            .into());
        }
        drop(masked);
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Shape;

    fn point(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn close(affine: Affine, from: Point, to: (f64, f64)) {
        let p = affine * kurbo::Point::new(from.x, from.y);
        assert!(
            (p.x - to.0).abs() < 1e-9 && (p.y - to.1).abs() < 1e-9,
            "{p:?} instead of {to:?}"
        );
    }

    #[test]
    fn two_marks_give_the_move_and_the_turn() {
        let design = [point(20., 30.), point(120., 30.)];
        // The same distance, turned a quarter clockwise.
        let turned = fit(design, [point(200., 50.), point(200., 150.)], false).unwrap();
        assert!((turned.rotation_degrees - 90.).abs() < 1e-9);
        assert_eq!((turned.scale, turned.error_mm), (1., 0.));
        close(turned.affine, design[0], (200., 50.));
        close(turned.affine, design[1], (200., 150.));
        close(turned.affine, point(20., 40.), (190., 50.));
        // Only moved: nothing turns at all.
        let moved = fit(design, [point(25., 28.), point(125., 28.)], false).unwrap();
        assert_eq!(moved.rotation_degrees, 0.);
        close(moved.affine, point(0., 0.), (5., -2.));
    }

    #[test]
    fn a_different_distance_is_shared_as_an_error_or_scaled_away() {
        let design = [point(50., 50.), point(150., 50.)];
        let measured = [point(50., 60.), point(151., 60.)];
        let kept = fit(design, measured, false).unwrap();
        assert!((kept.error_mm - 0.5).abs() < 1e-9);
        assert_eq!(kept.scale, 1.);
        close(kept.affine, design[0], (50.5, 60.));
        close(kept.affine, design[1], (150.5, 60.));
        let scaled = fit(design, measured, true).unwrap();
        assert!((scaled.scale - 1.01).abs() < 1e-9);
        assert_eq!(scaled.error_mm, 0.);
        assert_eq!(scaled.measured_distance_mm, 101.);
        close(scaled.affine, design[0], (50., 60.));
        close(scaled.affine, design[1], (151., 60.));
    }

    #[test]
    fn absurd_marks_are_refused() {
        let design = [point(50., 50.), point(150., 50.)];
        let refused = |design, measured| fit(design, measured, true).unwrap_err().to_string();
        let near = [point(50., 50.), point(60., 50.)];
        assert!(refused(near, design).contains("in the design are 10.0 mm apart"));
        assert!(refused(design, near).contains("on the material are 10.0 mm apart"));
        let other = refused(design, [point(50., 50.), point(154., 50.)]);
        assert!(other.contains("100.0 mm apart in the design and 104.0 mm"));
        let nowhere = [point(f64::NAN, 50.), point(150., 50.)];
        assert!(fit(design, nowhere, false).is_err());
        assert!(fit(design, [point(50., 50.), point(153., 50.)], false).is_ok());
    }

    #[test]
    fn the_whole_design_moves_and_must_stay_on_the_bed() {
        let square = |id: u64, x: f64| Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x,
            y: 50.,
            width: 10.,
            height: 10.,
            transform: Default::default(),
        };
        let mut document = Document {
            shapes: vec![square(1, 50.), square(2, 150.)],
            ..Document::default()
        };
        document.initialize_vector_bindings();
        let design = [point(50., 50.), point(150., 50.)];
        let up = |x: f64| fit(design, [point(x, 200.), point(x, 100.)], false).unwrap();
        let aligned = document.aligned_to_marks(&up(100.)).unwrap();
        let corner = |document: &Document, at: usize| {
            let (x, y, ..) = document.shapes[at].bounds();
            ((x * 1e6).round() / 1e6, (y * 1e6).round() / 1e6)
        };
        assert_eq!(corner(&aligned, 0), (100., 190.));
        assert_eq!(corner(&aligned, 1), (100., 90.));
        // Touching the edge is fine, 1 mm past it is not.
        assert!(document.aligned_to_marks(&up(290.)).is_ok());
        let past = document
            .aligned_to_marks(&up(291.))
            .unwrap_err()
            .to_string();
        assert!(
            past.contains("would go 1.0 mm past the edge of the bed"),
            "{past}"
        );
        // What is not output may go anywhere.
        document.set_output_ids(OutputScope::PRIMARY, &[1, 2], false);
        assert!(document.aligned_to_marks(&up(291.)).is_ok());
        document.set_object_state(&[2], None, Some(true));
        let locked = document
            .aligned_to_marks(&up(100.))
            .unwrap_err()
            .to_string();
        assert!(locked.starts_with("Unlock every object"), "{locked}");
    }
}
