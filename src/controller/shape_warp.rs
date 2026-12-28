//! Warping the selection, and giving warped objects their originals back,
//! each in one history step.
use super::*;
use crate::shape_warp::{MAX_WARPED_PIXELS, ShapeWarp};

impl Controller {
    /// Warp the targets as one. Objects warped already start again from
    /// their originals. Returns the ids of the shapes changed.
    pub fn warp_targets(
        &mut self,
        targets: &[SelectionTarget],
        warp: ShapeWarp,
    ) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        next.warp_shapes(&ids, warp, MAX_WARPED_PIXELS)
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        self.check_retained_candidate(&next)
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        let selection = composition::normalize_targets(self.document(), targets)?;
        self.commit_composition(next, selection, false)?;
        Ok(ids)
    }

    /// Give the warped targets their originals back, where they are now.
    /// Returns the ids released.
    pub fn release_warp(
        &mut self,
        targets: &[SelectionTarget],
    ) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        let released =
            (next.release_warps(&ids)).map_err(|e| CompositionError::validation(e.to_string()))?;
        if released.is_empty() {
            return Err(CompositionError::validation(
                "Select a warped object; one whose outline was edited since keeps its shape",
            ));
        }
        let selection = composition::normalize_targets(self.document(), targets)?;
        self.commit_composition(next, selection, false)?;
        Ok(released)
    }
}
