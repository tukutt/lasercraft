//! Mirroring the selection across a drawn line, in one history step.
use super::*;

impl Controller {
    /// Mirror the targets across the straight line `line`, or add mirrored
    /// copies of them with `copy`. The line may be among the targets; it stays
    /// as it is. Text, images and shapes stay editable. The mirrored objects
    /// are selected, with their originals when copied.
    pub fn mirror_targets(
        &mut self,
        targets: &[SelectionTarget],
        line: u64,
        copy: bool,
    ) -> Result<DuplicateResult, CompositionError> {
        self.composition_edit()?;
        let across = crate::flip::mirror_line(self.document(), line).ok_or_else(|| {
            CompositionError::validation("Choose one straight line to mirror across")
        })?;
        let mut roots = composition::normalize_targets(self.document(), targets)?;
        roots.retain(|target| *target != SelectionTarget::Shape { id: line });
        if roots.is_empty() {
            return Err(CompositionError::validation(
                "Select something to mirror besides the line",
            ));
        }
        if composition::resolve_targets(self.document(), &roots)?.contains(&line) {
            return Err(CompositionError::validation(
                "The line can't be part of a mirrored group",
            ));
        }
        let (document, mut result) = if copy {
            duplicated_document(self.document(), &roots)?
        } else {
            let result = DuplicateResult {
                shape_ids: Vec::new(),
                group_ids: Vec::new(),
                selection_targets: roots.clone(),
            };
            (self.document().clone(), result)
        };
        let mut next =
            crate::flip::mirrored_candidate(&document, &result.selection_targets, across)?;
        if copy {
            // An array among the copies goes on in the mirrored direction.
            next.follow_arrays(&document)?;
            result.selection_targets.splice(0..0, roots);
        }
        self.commit_composition(next, result.selection_targets.clone(), false)?;
        result.selection_targets = self.selection_targets.clone();
        Ok(result)
    }
}
