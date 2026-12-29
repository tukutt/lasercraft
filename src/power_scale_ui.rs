//! The Object tab's Power scale field: a percentage of the laser power the
//! settings of the selected objects give.
use super::*;
use crate::length_field_ui::LengthField;
use crate::number_step_ui::NumberStep;
use crate::shape_options_ui::line_input;

impl Studio {
    /// The selection's shared scale; None when empty, mixed or not lasered.
    fn selected_power_scale(&self) -> Option<f64> {
        let ids = self.power_scale_ids();
        let first = self.document.power_scale(*ids.first()?);
        ids.iter()
            .all(|id| self.document.power_scale(*id) == first)
            .then_some(first)
    }

    fn power_scale_ids(&self) -> Vec<u64> {
        if self.selection_tool() != Some(SheetTool::Laser) {
            return Vec::new();
        }
        lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .unwrap_or_default()
    }

    pub(super) fn ensure_power_scale_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scale = self.selected_power_scale();
        self.power_scale_field
            .get_or_insert_with(|| {
                LengthField::new(
                    false,
                    |this, _, text| this.commit_power_scale(text),
                    window,
                    cx,
                )
            })
            // A percentage reads the same in millimetres and inches.
            .show(scale, DisplayUnits::Mm, window, cx);
    }

    fn commit_power_scale(&mut self, text: &str) {
        let text = text.trim().trim_end_matches('%').trim_end();
        let shown = self.selected_power_scale();
        // The text as shown is not an edit.
        if shown.map_or_else(String::new, |v| DisplayUnits::Mm.format_length(v)) == text {
            return;
        }
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if let Some(field) = self.power_scale_field.as_mut() {
            field.forget();
        }
        match DisplayUnits::Mm.parse_length(text) {
            Some(percent) if lasercraft::power_scale::valid(percent) => {
                let arguments = json!({
                    "targets": self.selection.observed.targets,
                    "percent": percent,
                    "expected_selection_epoch": self.selection.observed.epoch,
                });
                self.dispatch_selection("set_power_scale", arguments, Transition::Composed);
            }
            None if text.is_empty() => {}
            _ => self.message = Notice::error("Enter a power scale from 1 to 200%"),
        }
    }

    pub(super) fn power_scale_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.power_scale_ids().is_empty() {
            return None;
        }
        let field = self.power_scale_field.as_ref()?;
        Some(
            div()
                .px(px(16.))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(tr("Power scale"))
                .child(line_input(
                    "power-scale",
                    "Percent of the power set for this object, 1 to 200; the result never goes above 100% power · Enter to apply",
                    field,
                    NumberStep::number(1., 200.),
                    cx,
                ))
                .child("%")
                .when(self.selected_power_scale().is_none(), |row| {
                    row.child(div().text_color(rgb(palette().text_muted)).child(tr("Mixed")))
                }),
        )
    }
}
