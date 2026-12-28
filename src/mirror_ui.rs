//! Mirroring the selection across a line drawn on the canvas: Arrange and
//! Object ▸ Mirror copy across line / Mirror across line.
use super::*;
use lasercraft::composition::SelectionTarget;
use lasercraft::flip::mirror_line;

impl Studio {
    /// The front-most selected straight line, with something else selected.
    fn selected_mirror_line(&self) -> Option<u64> {
        let targets = &self.selection.observed.targets;
        if targets.len() < 2 {
            return None;
        }
        (self.document.shapes.iter().rev().map(Shape::id))
            .filter(|id| targets.contains(&SelectionTarget::Shape { id: *id }))
            .find(|id| mirror_line(&self.document, *id).is_some())
    }

    pub(super) fn mirror_enabled(&self) -> bool {
        self.flip_enabled() && self.selected_mirror_line().is_some()
    }

    /// Mirror the rest of the selection across its line, or a copy of it.
    pub(super) fn mirror_selected(&mut self, copy: bool) {
        if let Some(reason) = self.flip_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let Some(line) = self.selected_mirror_line() else {
            self.message = Notice::info(
                "Select what to mirror together with a straight line to mirror across",
            );
            return;
        };
        self.dispatch_selection(
            "mirror_targets",
            json!({
                "targets": self.selection.observed.targets,
                "line": line,
                "copy": copy,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
            Transition::Composed,
        );
    }
}
