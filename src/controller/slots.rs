//! Resizing the slots, tabs and finger joints of the selection, in one
//! history step.
use super::*;
use crate::slots::{MovingSide, SlotSearch, resize_slots};

impl Controller {
    /// Give every slot, tab and finger joint of the targets that matches
    /// `search` the width `width_mm`. Returns the ids of the shapes changed.
    pub fn resize_slots(
        &mut self,
        targets: &[SelectionTarget],
        search: &SlotSearch,
        width_mm: f64,
        side: MovingSide,
    ) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        let (next, ids) = resize_slots(self.document(), targets, search, width_mm, side)?;
        let selection = composition::normalize_targets(self.document(), targets)?;
        self.commit_composition(next, selection, false)?;
        Ok(ids)
    }
}
