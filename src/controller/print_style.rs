//! What objects on an Inkjet layer print, and which images are printed.
use super::*;
use crate::print_style::PrintColoursEdit;

impl Controller {
    /// Change the colours the target shapes and texts print in, in one undoable
    /// edit. Images among them keep their own colours.
    pub fn set_print_colours(
        &mut self,
        targets: &[SelectionTarget],
        edit: &PrintColoursEdit,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        next.edit_print_colours(&ids, edit)?;
        self.commit_layers(next)
    }

    /// Put the target images on a layer that prints, or give them back to the
    /// laser, in one undoable edit. See [`Document::print_images`].
    pub fn set_images_printed(
        &mut self,
        targets: &[SelectionTarget],
        printed: bool,
        layer: Option<u8>,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        if printed {
            next.print_images(&ids, layer)?;
        } else {
            next.engrave_images(&ids)?;
        }
        self.commit_layers(next)
    }
}
