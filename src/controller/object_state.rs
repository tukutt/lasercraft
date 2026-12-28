//! Hide, Lock, Select same and Delete duplicates on the active sheet.
use super::{Controller, VectorState, remove_shapes};
use crate::composition::{self, CompositionError, SelectionChange, SelectionTarget};
use crate::object_state::{SameProperty, duplicate_shape_ids, same_shape_ids};

impl Controller {
    /// Hide or show, lock or unlock targets in one undoable edit; `None` keeps that state.
    pub fn set_object_state(
        &mut self,
        targets: &[SelectionTarget],
        hidden: Option<bool>,
        locked: Option<bool>,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        next.set_object_state(&ids, hidden, locked);
        if next == *self.document {
            return Ok(false);
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }

    /// Scale the laser power of targets to `percent` of their settings' power,
    /// in one undoable edit; 100 takes the scale off.
    pub fn set_power_scale(
        &mut self,
        targets: &[SelectionTarget],
        percent: f64,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        if !crate::power_scale::valid(percent) {
            return Err(CompositionError::validation(
                "Power scale must be 1 to 200%",
            ));
        }
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        next.set_power_scale(&ids, percent);
        if next == *self.document {
            return Ok(false);
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }

    /// Move the whole design so that its two `design` points lie on the
    /// `measured` ones; one undoable edit. See `crate::print_and_cut`.
    pub fn align_to_marks(
        &mut self,
        design: [crate::model::Point; 2],
        measured: [crate::model::Point; 2],
        scale: bool,
    ) -> Result<(bool, crate::print_and_cut::MarkFit), CompositionError> {
        self.composition_edit()?;
        let fit = crate::print_and_cut::fit(design, measured, scale)?;
        let next = self.document().aligned_to_marks(&fit)?;
        if next == *self.document {
            return Ok((false, fit));
        }
        Ok((self.commit_transformed_target(next)?, fit))
    }

    /// Replace the selection with every pickable shape that shares `property` with the targets.
    pub fn select_same(
        &mut self,
        targets: &[SelectionTarget],
        property: SameProperty,
    ) -> Result<VectorState, CompositionError> {
        let ids = composition::resolve_targets(self.document(), targets)?;
        let same = same_shape_ids(self.document(), &ids, property);
        if same.is_empty() {
            return Err(CompositionError::validation(
                "Nothing shown and unlocked matches the selection",
            ));
        }
        self.select_targets(
            same.into_iter()
                .map(|id| SelectionTarget::Shape { id })
                .collect(),
            SelectionChange::Replace,
        )
    }

    /// Delete unlocked shapes that repeat a shape behind them; returns their ids.
    pub fn delete_duplicates(&mut self) -> Result<Vec<u64>, CompositionError> {
        self.composition_edit()?;
        let ids = duplicate_shape_ids(self.document());
        if ids.is_empty() {
            return Ok(ids);
        }
        let mut next = self.document().clone();
        remove_shapes(&mut next, self.document(), &ids);
        composition::sort_members(&mut next)?;
        let selection: Vec<_> = self
            .selection_targets
            .iter()
            .copied()
            .filter(|target| !matches!(target, SelectionTarget::Shape { id } if ids.contains(id)))
            .collect();
        let selection = composition::normalize_targets(&next, &selection).unwrap_or_default();
        self.commit_composition(next, selection, false)?;
        Ok(ids)
    }
}
