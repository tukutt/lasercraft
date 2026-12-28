//! Stencil bridges, and bolder or thinner outlines, of selected shapes and
//! text; each in one history step.
use super::*;
use crate::path_ops::{Corner, MAX_OFFSET_MM, offset};
use crate::stencil::{MAX_BRIDGE_MM, bridged};

/// The shapes an outline edit changed, and how many of them were text.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OutlineEdit {
    pub ids: Vec<u64>,
    /// Texts and codes that became plain outlines.
    pub converted: usize,
}

impl Controller {
    /// Leave bridges `width_mm` wide across every hole of the targets, at
    /// `degrees` clockwise from pointing right, so that no middle falls out
    /// once they are cut. Targets without holes are left as they are.
    pub fn bridge_targets(
        &mut self,
        targets: &[SelectionTarget],
        width_mm: f64,
        degrees: f64,
    ) -> Result<OutlineEdit, CompositionError> {
        self.composition_edit()?;
        if !(width_mm > 0. && width_mm <= MAX_BRIDGE_MM) || !degrees.is_finite() {
            return Err(CompositionError::validation(
                "Bridge width must be more than 0 and at most 25.4 mm",
            ));
        }
        let mut changed = Vec::new();
        for (id, path) in self.closed_target_paths(targets, "bridge")? {
            let outline = bridged(&path, width_mm, degrees).map_err(|_| {
                CompositionError::validation(format!(
                    "Bridges can't hold every middle of shape #{id}; try another width or direction"
                ))
            })?;
            if let Some(outline) = outline {
                if outline.contours.is_empty() {
                    return Err(CompositionError::validation(format!(
                        "Nothing is left of shape #{id}; use narrower bridges"
                    )));
                }
                changed.push((id, outline));
            }
        }
        if changed.is_empty() {
            return Err(CompositionError::validation(
                "Nothing to bridge: the selection has no holes",
            ));
        }
        self.replace_outlines(targets, changed)
    }

    /// Move the outlines of the targets outwards by `distance_mm`, or inwards
    /// when it is negative, each in place.
    pub fn bolden_targets(
        &mut self,
        targets: &[SelectionTarget],
        distance_mm: f64,
        corner: Corner,
    ) -> Result<OutlineEdit, CompositionError> {
        self.composition_edit()?;
        if !(distance_mm != 0. && distance_mm.abs() <= MAX_OFFSET_MM) {
            return Err(CompositionError::validation(
                "The distance must be more than 0 and at most 25.4 mm",
            ));
        }
        let mut changed = Vec::new();
        for (id, path) in self.closed_target_paths(targets, "bolden or thin")? {
            let outline = offset(&[path], distance_mm, corner, false).map_err(|e| {
                CompositionError::validation(format!("Shape #{id} can't be changed: {e}"))
            })?;
            if outline.contours.is_empty() {
                return Err(CompositionError::validation(format!(
                    "Nothing is left of shape #{id}; use a smaller distance"
                )));
            }
            changed.push((id, outline));
        }
        if changed.is_empty() {
            return Err(CompositionError::validation("Select shapes or text first"));
        }
        self.replace_outlines(targets, changed)
    }

    /// Put `outlines` in the place of their shapes, keeping the selection.
    fn replace_outlines(
        &mut self,
        targets: &[SelectionTarget],
        outlines: Vec<(u64, crate::compound::CompoundOutline)>,
    ) -> Result<OutlineEdit, CompositionError> {
        let mut next = self.document().clone();
        let mut edit = OutlineEdit {
            ids: Vec::new(),
            converted: 0,
        };
        for (id, outline) in outlines {
            let shape = (next.shapes.iter_mut())
                .find(|s| s.id() == id)
                .ok_or_else(|| CompositionError::validation("Missing shape"))?;
            if matches!(shape, Shape::Text { .. } | Shape::Code { .. }) {
                edit.converted += 1;
            }
            *shape = Shape::Outline {
                id,
                outline,
                transform: CurveTransform::default(),
            };
            edit.ids.push(id);
        }
        let selection = composition::normalize_targets(self.document(), targets)?;
        self.commit_composition(next, selection, false)?;
        Ok(edit)
    }
}
