//! The compound path action beside Combine: Compound
//! joins two or more shapes, Release splits a compound path into its contours.
use super::*;

impl Studio {
    /// `make_compound` or `release_compound`, whichever fits the selection.
    pub(crate) fn compound_action(&self) -> Option<&'static str> {
        if self.scene != Scene::Editor || self.composition_blocker().is_some() {
            return None;
        }
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let compound = self.document.shapes.iter().any(|shape| {
            ids.contains(&shape.id())
                && matches!(shape, Shape::Outline { outline, .. } if outline.contours.len() > 1)
        });
        match ids.len() {
            1 if compound => Some("release_compound"),
            n if n >= 2 => Some("make_compound"),
            _ => None,
        }
    }
    /// Compound or Release, when one of them fits the selection.
    pub(crate) fn compound_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let action = self.compound_action()?;
        let (kind, hint) = match action {
            "release_compound" => (
                Icon::Release,
                "Release: split the compound path into one path per contour",
            ),
            _ => (
                Icon::Compound,
                "Compound: join the shapes into one path; shapes inside others become holes",
            ),
        };
        Some(
            object_actions_ui::action_button("object-Compound", kind, false)
                .on_hover(Studio::hint(hint, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dispatch_selection(
                        action,
                        json!({
                            "targets": this.selection.observed.targets,
                            "expected_selection_epoch": this.selection.observed.epoch,
                        }),
                        Transition::Composed,
                    );
                    cx.notify();
                })),
        )
    }
}
