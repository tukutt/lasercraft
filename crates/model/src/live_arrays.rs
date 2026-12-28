//! Arrays that stay editable: which shapes an array was made from, which are
//! its copies, and the layout that places them.
//!
//! Shapes are tracked one by one, so groups inside or around an array may
//! change freely. The controller brings the copies in line whenever an edit
//! changes the source, the path followed or the layout.
use crate::arrays::{ArrayLayout, MAX_ARRAY_ITEMS};
use crate::curves::CurveTransform;
use crate::model::{Document, DocumentError, Point, Shape};
use kurbo::{Affine, PathEl};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveArray {
    pub id: u64,
    pub layout: ArrayLayout,
    /// Turns, mirrors and skews of the whole array since it was made; the
    /// layout is worked out as it was before them.
    #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
    pub frame: CurveTransform,
    /// The shapes copied.
    pub source: Vec<u64>,
    /// For every copy, in the layout's order, the copy of each source shape.
    /// `null` is a gap: that copy was deleted or changed on its own.
    pub copies: Vec<Vec<Option<u64>>>,
}

fn invalid(message: &str) -> DocumentError {
    DocumentError::Invalid(message.into())
}

impl LiveArray {
    pub fn copy_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.copies.iter().flatten().flatten().copied()
    }
    /// The source and every copy.
    pub fn members(&self) -> Vec<u64> {
        self.source.iter().copied().chain(self.copy_ids()).collect()
    }
    /// How many items it makes, the source included.
    pub fn items(&self) -> usize {
        self.copies.len() + 1
    }
    pub fn path(&self) -> Option<u64> {
        match self.layout {
            ArrayLayout::Path(path) => Some(path.path),
            _ => None,
        }
    }

    /// Follow `map`, which was applied to the source and all copies (and the
    /// path): moves and even scales go into the layout, the rest into the
    /// frame.
    pub fn follow(&mut self, map: Affine) -> Result<(), DocumentError> {
        let one = |v: f64| if (v - 1.).abs() < 1e-9 { 1. } else { v };
        let [a, b, c, d, ..] = map.as_coeffs();
        let straight = b.abs() < 1e-9 && c.abs() < 1e-9 && a > 0. && d > 0.;
        let even = straight && (a - d).abs() < 1e-9;
        if self.frame.is_identity() {
            match &mut self.layout {
                ArrayLayout::Grid(grid) if straight => {
                    grid.x_spacing *= one(a);
                    grid.y_spacing *= one(d);
                    return Ok(());
                }
                ArrayLayout::Circular(circle) if even && circle.center.is_some() => {
                    circle.center = circle.center.map(|p| {
                        let p = map * kurbo::Point::new(p.x, p.y);
                        Point { x: p.x, y: p.y }
                    });
                    return Ok(());
                }
                ArrayLayout::Path(path) if even => {
                    path.spacing_mm = path.spacing_mm.map(|mm| mm * one(a));
                    return Ok(());
                }
                _ => {}
            }
        }
        self.frame = CurveTransform::from_affine(map * self.frame.affine())
            .map_err(|e| DocumentError::Invalid(e.to_string()))?;
        Ok(())
    }
}

/// Points that move with a shape however the move is stored.
fn anchors(shape: &Shape) -> Option<Vec<kurbo::Point>> {
    if let Shape::Bitmap {
        asset, transform, ..
    } = shape
    {
        let corners = asset.corners(*transform).ok()?;
        return Some(corners.iter().map(|p| (p.x, p.y).into()).collect());
    }
    let path = crate::path_ops::world_curves(shape).ok()?;
    let points = path.elements().iter().flat_map(|el| match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => vec![p],
        PathEl::QuadTo(p, q) => vec![p, q],
        PathEl::CurveTo(p, q, r) => vec![p, q, r],
        PathEl::ClosePath => vec![],
    });
    Some(points.collect())
}

/// Whether `map` moves anything by more than rounding.
pub fn moves(map: Affine) -> bool {
    (map.as_coeffs().iter())
        .zip(Affine::IDENTITY.as_coeffs())
        .any(|(a, b)| (a - b).abs() > 1e-6)
}

/// The one map that took every shape of `ids` from where it was in `before`
/// to where it is in `after`; `None` when they changed in another way.
pub fn moved_together(before: &Document, after: &Document, ids: &[u64]) -> Option<Affine> {
    let find = |document: &Document| -> HashMap<u64, usize> {
        (document.shapes.iter().enumerate())
            .map(|(i, s)| (s.id(), i))
            .collect()
    };
    let (old, new) = (find(before), find(after));
    let mut pairs = Vec::new();
    for id in ids {
        let from = anchors(&before.shapes[*old.get(id)?])?;
        let to = anchors(&after.shapes[*new.get(id)?])?;
        if from.len() != to.len() {
            return None;
        }
        pairs.extend(from.into_iter().zip(to));
    }
    let (p0, q0) = *pairs.first()?;
    let far = |p: kurbo::Point| (p - p0).hypot();
    let &(p1, q1) = (pairs.iter()).max_by(|a, b| far(a.0).total_cmp(&far(b.0)))?;
    let (u, u2) = (p1 - p0, q1 - q0);
    if u.hypot() < 1e-6 {
        return None;
    }
    let area = |p: kurbo::Point| u.cross(p - p0).abs();
    let &(p2, q2) = (pairs.iter()).max_by(|a, b| area(a.0).total_cmp(&area(b.0)))?;
    let (v, v2) = if area(p2) > 1e-6 * u.hypot2() {
        (p2 - p0, q2 - q0)
    } else {
        // All on one line: taken as turned and scaled, not mirrored.
        let square = |v: kurbo::Vec2| kurbo::Vec2::new(-v.y, v.x);
        (square(u), square(u2))
    };
    let from = Affine::new([u.x, u.y, v.x, v.y, p0.x, p0.y]);
    let to = Affine::new([u2.x, u2.y, v2.x, v2.y, q0.x, q0.y]);
    let map = to * from.inverse();
    (pairs.iter())
        .all(|(p, q)| (map * *p - *q).hypot() < 1e-5)
        .then_some(map)
}

impl Document {
    /// The array shape `id` is in: as a copy, or else as part of the source
    /// of the last one made.
    pub fn array_of(&self, id: u64) -> Option<&LiveArray> {
        (self.arrays.iter())
            .find(|array| array.copy_ids().any(|copy| copy == id))
            .or_else(|| self.arrays.iter().rfind(|a| a.source.contains(&id)))
    }

    /// How many numbers one item of `array` uses up for its shape `id`: one,
    /// or as many as the array copied with it has items.
    pub fn numbers_before(&self, array: &LiveArray, id: u64) -> u32 {
        (self.arrays.iter())
            .take_while(|inner| inner.id != array.id)
            .filter(|inner| inner.members().contains(&id))
            .filter(|inner| inner.copy_ids().any(|copy| array.source.contains(&copy)))
            .map(|inner| inner.items() as u32)
            .fold(1, u32::saturating_mul)
    }

    /// How many numbers the text `id` and all its copies use up.
    pub fn numbers_used(&self, id: u64) -> u32 {
        let mut offsets = vec![(id, 0u32)];
        let mut used = 1;
        for array in &self.arrays {
            for (k, source) in array.source.iter().enumerate() {
                let Some(&(_, offset)) = offsets.iter().find(|(id, _)| id == source) else {
                    continue;
                };
                let step = self.numbers_before(array, *source);
                for (i, copy) in array.copies.iter().enumerate() {
                    // A gap keeps its number.
                    let at = (i as u32 + 1).saturating_mul(step).saturating_add(offset);
                    used = used.max(at.saturating_add(1));
                    offsets.extend(copy[k].map(|copy| (copy, at)));
                }
            }
        }
        used
    }

    pub fn next_array_id(&self) -> u64 {
        self.arrays.iter().map(|a| a.id).max().unwrap_or(0) + 1
    }

    /// Forget the arrays the shapes `ids` are in; every shape stays. Returns
    /// how many there were.
    pub fn release_arrays(&mut self, ids: &[u64]) -> usize {
        let before = self.arrays.len();
        self.arrays
            .retain(|array| !array.members().iter().any(|id| ids.contains(id)));
        before - self.arrays.len()
    }

    /// Keep only the arrays whose source and path are all here, with gaps
    /// for the copies that are not.
    pub fn prune_arrays(&mut self) {
        let here: HashSet<u64> = self.shapes.iter().map(Shape::id).collect();
        self.arrays.retain_mut(|array| {
            for id in array.copies.iter_mut().flatten() {
                *id = id.filter(|id| here.contains(id));
            }
            array.source.iter().all(|id| here.contains(id))
                && array.path().is_none_or(|id| here.contains(&id))
                && array.copy_ids().next().is_some()
        });
    }

    /// Take the arrays along that were moved whole since `before`, shapes,
    /// copies and path alike.
    pub fn follow_arrays(&mut self, before: &Self) -> Result<(), DocumentError> {
        let mut arrays = std::mem::take(&mut self.arrays);
        for array in &mut arrays {
            let mut all = array.members();
            all.extend(array.path());
            let map = moved_together(before, self, &all);
            if let Some(map) = map.filter(|map| moves(*map)) {
                array.follow(map)?;
            }
        }
        self.arrays = arrays;
        Ok(())
    }

    /// Give copies the arrays of what they copy: each array of `source`
    /// whose shapes and path `map` all copies.
    pub fn copy_arrays(&mut self, source: &Self, map: &HashMap<u64, u64>) {
        for array in &source.arrays {
            let mut array = array.clone();
            let mut whole = true;
            for id in array
                .source
                .iter_mut()
                .chain(array.copies.iter_mut().flatten().flatten())
            {
                match map.get(id) {
                    Some(copy) => *id = *copy,
                    None => whole = false,
                }
            }
            if let ArrayLayout::Path(path) = &mut array.layout {
                match map.get(&path.path) {
                    Some(copy) => path.path = *copy,
                    None => whole = false,
                }
            }
            if whole {
                array.id = self.next_array_id();
                self.arrays.push(array);
            }
        }
    }

    pub(crate) fn validate_arrays(&self) -> Result<(), DocumentError> {
        if self.arrays.is_empty() {
            return Ok(());
        }
        let here: HashSet<u64> = self.shapes.iter().map(Shape::id).collect();
        let mut ids = HashSet::new();
        let mut copied = HashSet::new();
        for array in &self.arrays {
            let source: HashSet<u64> = array.source.iter().copied().collect();
            if array.id == 0
                || !ids.insert(array.id)
                || source.is_empty()
                || source.len() != array.source.len()
                || array.copies.len() > MAX_ARRAY_ITEMS as usize
                || (array.copies.iter()).any(|copy| copy.len() != array.source.len())
            {
                return Err(invalid("An array is malformed"));
            }
            if !(array.members().iter().copied())
                .chain(array.path())
                .all(|id| here.contains(&id))
            {
                return Err(invalid("An array references a missing shape"));
            }
            if array.path().is_some_and(|id| source.contains(&id))
                || !array.copy_ids().all(|id| {
                    !source.contains(&id) && array.path() != Some(id) && copied.insert(id)
                })
            {
                return Err(invalid("A shape can be a copy in one array only"));
            }
            (array.frame.validate()).map_err(|e| DocumentError::Invalid(e.to_string()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arrays::{CircularArray, GridArray, GridSpacing};

    fn square(id: u64, x: f64, y: f64) -> Shape {
        Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x,
            y,
            width: 10.,
            height: 10.,
            transform: Default::default(),
        }
    }
    fn document(shapes: Vec<Shape>) -> Document {
        Document {
            shapes,
            ..Default::default()
        }
        .with_vector_bindings()
    }
    fn array(layout: ArrayLayout) -> LiveArray {
        LiveArray {
            id: 1,
            layout,
            frame: Default::default(),
            source: vec![1],
            copies: vec![vec![Some(2)]],
        }
    }

    #[test]
    fn a_common_move_is_told_from_separate_edits() {
        let before = document(vec![square(1, 10., 10.), square(2, 30., 10.)]);
        let turn = Affine::translate((7., 3.)) * Affine::rotate(0.4) * Affine::scale(1.5);
        let mut after = before.clone();
        for shape in &mut after.shapes {
            shape.retransform(turn).unwrap();
        }
        let found = moved_together(&before, &after, &[1, 2]).unwrap();
        for (a, b) in found.as_coeffs().iter().zip(turn.as_coeffs()) {
            assert!((a - b).abs() < 1e-9, "{found:?}");
        }
        // The same move stored in the shape's own box instead.
        let moved = document(vec![square(1, 15., 10.), square(2, 35., 10.)]);
        let found = moved_together(&before, &moved, &[1, 2]).unwrap();
        assert!((found.translation() - kurbo::Vec2::new(5., 0.)).hypot() < 1e-9);
        let one = document(vec![square(1, 15., 10.), square(2, 30., 10.)]);
        assert!(moved_together(&before, &one, &[1, 2]).is_none());
        assert!(moved_together(&before, &one, &[1]).is_some());
    }

    #[test]
    fn a_layout_follows_moves_and_scales_and_a_frame_the_rest() {
        let grid = ArrayLayout::Grid(GridArray {
            columns: 2,
            rows: 1,
            x_spacing: 5.,
            y_spacing: 2.,
            spacing: GridSpacing::BetweenEdges,
        });
        let mut a = array(grid);
        a.follow(Affine::translate((9., 9.))).unwrap();
        assert_eq!(a, array(grid));
        a.follow(Affine::scale_non_uniform(2., 3.)).unwrap();
        let ArrayLayout::Grid(scaled) = a.layout else {
            panic!("a grid")
        };
        assert_eq!((scaled.x_spacing, scaled.y_spacing), (10., 6.));
        a.follow(Affine::rotate(1.)).unwrap();
        assert!(!a.frame.is_identity());
        let mut round = array(ArrayLayout::Circular(CircularArray {
            center: Some(Point { x: 50., y: 60. }),
            ..Default::default()
        }));
        round.follow(Affine::translate((5., -5.))).unwrap();
        let ArrayLayout::Circular(circle) = round.layout else {
            panic!("a circle")
        };
        assert_eq!(circle.center, Some(Point { x: 55., y: 55. }));
    }

    #[test]
    fn arrays_are_saved_and_wrong_ones_refused() {
        let mut d = document(vec![square(1, 10., 10.), square(2, 30., 10.)]);
        let old = d.to_json().unwrap();
        assert!(!String::from_utf8_lossy(&old).contains("arrays"));
        d.arrays
            .push(array(ArrayLayout::Grid(GridArray::default())));
        d.arrays[0].copies.push(vec![None]);
        let opened = Document::from_json(&d.to_json().unwrap()).unwrap();
        assert_eq!(opened, d);
        let refused = |change: fn(&mut LiveArray)| {
            let mut d = d.clone();
            change(&mut d.arrays[0]);
            d.validate().unwrap_err().to_string()
        };
        assert!(refused(|a| a.source = vec![9]).contains("missing"));
        assert!(refused(|a| a.source.clear()).contains("malformed"));
        assert!(refused(|a| a.copies[0] = vec![Some(1)]).contains("one array"));
        d.shapes.pop();
        d.prune_arrays();
        assert!(d.arrays.is_empty());
    }
}
