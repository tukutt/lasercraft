//! Nesting the selection, and copies of it, inside a closed shape, in one
//! history step.
use super::*;
use crate::shape_nesting::{Missing, ShapeNestOptions, ShapePlacement, shape_nest_plan};

/// What nesting inside a shape did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ShapeNestResult {
    /// Everything on the sheet, originals and copies.
    pub placed: Vec<SelectionTarget>,
    /// The parts there was no room for, and how many of each are missing. A
    /// part none of which fits stays where it was.
    pub missing: Vec<Missing>,
    /// Share of the sheet the parts cover, in percent.
    pub utilisation_percent: f64,
}

impl Controller {
    /// Pack the targets into the closed shape `options.sheet`, clear of its
    /// holes, adding copies to reach the number wanted or to fill it. The
    /// sheet may be among the targets and stays as it is.
    pub fn nest_in_shape(
        &mut self,
        targets: &[SelectionTarget],
        options: &ShapeNestOptions,
    ) -> Result<ShapeNestResult, CompositionError> {
        self.composition_edit()?;
        let plan = shape_nest_plan(self.document(), targets, options)?;
        let mut next = self.document().clone();
        let mut placed = Vec::with_capacity(plan.placements.len());
        // Copies first, while the originals are still where the plan saw them.
        let (originals, copies): (Vec<ShapePlacement>, Vec<ShapePlacement>) =
            plan.placements.into_iter().partition(|p| p.original);
        for p in copies.into_iter().chain(originals) {
            let moved = if p.original {
                vec![p.target]
            } else {
                let (copied, added) = duplicated_document(&next, &[p.target])?;
                next = copied;
                added.selection_targets
            };
            let before = next.clone();
            if p.degrees == 0. {
                next = translated_targets_document(&next, &moved, p.dx, p.dy)?;
            } else {
                let ids = composition::resolve_targets(&next, &moved)?;
                for shape in next.shapes.iter_mut().filter(|s| ids.contains(&s.id())) {
                    shape.retransform(p.affine())?;
                }
            }
            if !p.original {
                next.follow_arrays(&before)?;
            }
            placed.extend(moved);
        }
        self.commit_composition(next, placed, false)?;
        Ok(ShapeNestResult {
            placed: self.selection_targets.clone(),
            missing: plan.missing,
            utilisation_percent: plan.used_percent,
        })
    }
}
