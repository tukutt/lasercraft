//! Fine-point blade settings in Properties: cut pressure, speed, passes and
//! whether the material lies on the electrostatic mat.
use super::*;
use lasercraft::material_context::{
    BLADE_PRESSURE_RANGE_G, BLADE_SPEED_RANGE_MM_S, BladeSettings, BladeSettingsPatch,
};

impl Studio {
    /// The selection's blade settings when the blade cuts every selected object.
    pub(super) fn active_blade(&self) -> Option<BladeSettings> {
        if self.document.tool != SheetTool::FineBlade {
            return None;
        }
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let mut first = None;
        for id in ids {
            let binding = self
                .document
                .vector_assignment(id)
                .ok()
                .filter(|b| b.active_operation.is_output())?;
            first = first.or(Some(binding.blade.settings));
        }
        first
    }

    fn patch_blade(&mut self, patch: BladeSettingsPatch) {
        let command = cmd::Command::PatchTargetsBladeSettings(cmd::PatchTargetsBladeSettingsArgs {
            targets: self.selection.observed.targets.clone(),
            patch,
            expected_selection_epoch: self.selection.observed.epoch,
        });
        self.patch_tool_settings(command);
    }

    pub(super) fn blade_controls(&self, blade: BladeSettings, cx: &mut Context<Self>) -> Div {
        // The last step stops at the end of the range.
        let pressure = |delta: i32| {
            let next = (i32::from(blade.pressure_g) + delta).clamp(
                i32::from(*BLADE_PRESSURE_RANGE_G.start()),
                i32::from(*BLADE_PRESSURE_RANGE_G.end()),
            ) as u16;
            (next != blade.pressure_g).then(|| BladeSettingsPatch {
                pressure_g: Some(next),
                ..Default::default()
            })
        };
        let speed = |delta: f64| {
            let next = (blade.speed_mm_s + delta).clamp(
                *BLADE_SPEED_RANGE_MM_S.start(),
                *BLADE_SPEED_RANGE_MM_S.end(),
            );
            (next != blade.speed_mm_s).then(|| BladeSettingsPatch {
                speed_mm_s: Some(next),
                ..Default::default()
            })
        };
        let passes = |delta: i8| {
            blade
                .passes
                .checked_add_signed(delta)
                .filter(|p| (1..=10).contains(p))
                .map(|p| BladeSettingsPatch {
                    passes: Some(p),
                    ..Default::default()
                })
        };
        div()
            .debug_selector(|| "blade-settings".into())
            .px(px(18.))
            .mt(px(10.))
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.tool_stepper(
                "blade-pressure",
                "Pressure (g)",
                blade.pressure_g.to_string(),
                pressure(-5),
                pressure(5),
                Self::patch_blade,
                cx,
            ))
            .child(self.tool_stepper(
                "blade-speed",
                "Speed (mm/s)",
                format!("{}", blade.speed_mm_s),
                speed(-5.),
                speed(5.),
                Self::patch_blade,
                cx,
            ))
            .child(self.tool_stepper(
                "blade-passes",
                "Passes",
                blade.passes.to_string(),
                passes(-1),
                passes(1),
                Self::patch_blade,
                cx,
            ))
            .child(div().text_color(rgb(palette().text_muted)).child(tr(
                if self.document.electrostatic_mat {
                    "Fit the fine-point blade and lay the material flat on the electrostatic mat."
                } else {
                    "Fit the fine-point blade and stick the material to a cutting mat."
                },
            )))
    }

    /// Whether the sheet's material lies on the electrostatic mat.
    pub(super) fn mat_row(&self, cx: &mut Context<Self>) -> Div {
        let on = self.document.electrostatic_mat;
        div()
            .h(px(32.))
            .px(px(16.))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.))
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(tr("Electrostatic mat")),
            )
            .child(
                div()
                    .id("electrostatic-mat")
                    .debug_selector(|| "electrostatic-mat".into())
                    .px(px(10.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().success
                    } else {
                        palette().border
                    }))
                    .when(on, |el| el.bg(rgb(palette().success_soft)))
                    .cursor_pointer()
                    .child(tr(if on { "On" } else { "Off" }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_sheet_tool(SheetTool::FineBlade, Some(!on));
                        cx.notify();
                    })),
            )
    }
}
